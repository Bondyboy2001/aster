"""Compare 16 and 32 in-flight reads on the same 160 pages, in isolated homes."""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from datetime import UTC, datetime
from pathlib import Path

import pymupdf
from blake3 import blake3

home = Path.home() / "Library/Application Support/aster"
source = home / "benchmark/v2"
out = home / "benchmark/chandra-scaling-20261213"
app = "orchid-ocr-chandra"
binary = Path(__file__).resolve().parents[1] / "target/release/aster"


def now():
    return datetime.now(UTC).isoformat()


def save(name, data):
    tmp = out / (name + ".tmp")
    tmp.write_text(json.dumps(data))
    tmp.replace(out / (name + ".json"))


def modal(*args):
    return json.loads(subprocess.check_output(["modal", *args, "--json"], timeout=30))


def billing():
    return [
        r
        for r in modal(
            "billing", "report", "--for", "today", "-r", "h", "--show-resources"
        )
        if r["description"] == app
    ]


def build():
    out.mkdir(exist_ok=True, parents=True)
    pdf = out / "source.pdf"
    if not pdf.exists():
        with pymupdf.open(source / "source.pdf") as original, pymupdf.open() as book:
            assert len(original) == 150
            book.insert_pdf(original)
            for n in range(10):
                book.insert_pdf(original, from_page=n * 15, to_page=n * 15)
                book[-1].insert_text((36, 32), f"Supplement {n + 1}")
            book.save(pdf)
    return pdf


def run(limit):
    pdf = build()
    key = blake3(pdf.read_bytes()).hexdigest()[:16]
    name = f"run-{limit}"
    if (out / (name + ".json")).exists():
        raise RuntimeError("Run already recorded")
    deployed = next(a for a in modal("app", "list") if a["description"] == app)
    assert int(deployed["tasks"]) == 0
    save(name + "-before", billing())
    with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryFile() as log:
        root = Path(tmp)
        docs = root / "docs"
        docs.mkdir()
        (docs / (key + ".pdf")).symlink_to(pdf)
        (docs / (key + ".json")).write_text(
            json.dumps({"id": key, "name": "Scaling.pdf", "pages": 160, "addedAt": 0})
        )
        (root / "chandra.json").symlink_to(home / "chandra.json")
        (root / "settings.json").write_text(
            json.dumps({"engine": "chandra", "outputDir": tmp})
        )
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]

        def api(path, data=None):
            req = urllib.request.Request(
                f"http://127.0.0.1:{port}/api/" + path,
                None if data is None else json.dumps(data).encode(),
                {"Content-Type": "application/json"},
            )
            with urllib.request.urlopen(req, timeout=30) as res:
                return json.loads(res.read() or b"null")

        proc = subprocess.Popen(
            [binary],
            env=dict(
                os.environ,
                ASTER_HOME=tmp,
                ASTER_PORT=str(port),
                ASTER_BENCH_TRACE="1",
                ASTER_FAKE="0",
                ASTER_PREWARM="0",
            ),
            stdout=log,
            stderr=log,
        )
        try:
            for _ in range(100):
                assert proc.poll() is None
                try:
                    doc = api("docs")[0]
                    break
                except OSError:
                    time.sleep(0.1)
            assert doc["done"] == 0 and api("settings")["engine"] == "chandra"
            path = "docs/" + key
            result = {
                "id": key,
                "engine": "chandra",
                "started": now(),
                "limit": limit,
                "progress": [],
                "finished": False,
            }
            start = time.monotonic()
            # Both requests join the same job before the first page is rendered.
            # Splitting the baseline keeps each request below the two-worker threshold.
            pages = list(range(1, 161))
            for batch in [pages] if limit == 32 else [pages[:80], pages[80:]]:
                api(path + "/run", {"pages": batch})
            last = -1
            while True:
                doc = api("docs")[0]
                elapsed = round(time.monotonic() - start, 3)
                if doc["done"] != last or not doc["running"]:
                    last = doc["done"]
                    result["progress"].append([elapsed, last])
                    trace = os.pread(log.fileno(), 1000000, 0).decode(errors="ignore")
                    warm = [
                        line.split()[-1]
                        for line in trace.splitlines()
                        if "benchmark warm " in line
                    ]
                    result.update(
                        elapsed=elapsed,
                        warmup=int(warm[0]) / 1000 if warm else None,
                        retries=trace.count("benchmark retry"),
                        failed=doc["failed"],
                    )
                    if not doc["running"]:
                        result.update(
                            finished=True, ended=now(), pages=api(path + "/pages")
                        )
                    save(name, result)
                    print(
                        now(),
                        limit,
                        elapsed,
                        last,
                        result["warmup"],
                        result["retries"],
                        flush=True,
                    )
                if not doc["running"]:
                    break
                if elapsed > 1500:
                    raise TimeoutError(name)
                time.sleep(0.35)
        finally:
            proc.terminate()
            proc.wait(timeout=15)


if __name__ == "__main__":
    limit = int(sys.argv[1])
    assert limit in (16, 32)
    run(limit)


def check_quality(limits=(16, 32)):
    """Grade the original reference pages and compare all Markdown verbatim."""
    from evaluate import grade_all

    refs = json.loads((source / "source.json").read_text())
    markdown = []
    for limit in limits:
        trial = json.loads((out / f"run-{limit}.json").read_text())
        assert trial["finished"] and len(trial["pages"]) == 160
        readings = sorted(trial["pages"], key=lambda p: p["page"])
        assert [p["page"] for p in readings] == list(range(1, 161))
        markdown.append([p["md"] for p in readings])
        items = [(s, readings[s["page"] - 1]) for s in refs]
        for (_, p), result in zip(items, grade_all(items), strict=True):
            p.update(result)
        graded = out / f"graded-{limit}.json"
        save(graded.stem, readings[: len(refs)])
        score = subprocess.check_output(
            [
                "bun",
                "-e",
                'import {scores,defaults} from "./web/src/lib/benchmark.ts"; console.log(JSON.stringify(scores(await Bun.file(Bun.argv.at(-1)).json(), defaults)))',
                str(graded),
            ],
            cwd=binary.parents[2],
            text=True,
        )
        print(limit, score, "truncated", sum(p["truncated"] for p in readings))
        save(f"score-{limit}", json.loads(score))
    changed = [
        i
        for i, versions in enumerate(zip(*markdown, strict=True), 1)
        if len(set(versions)) > 1
    ]
    save("changed" if len(limits) == 2 else "changed-all", changed)
    print("Different markdown", changed)
