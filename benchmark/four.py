"""Paid Chandra benchmark. Synthetic pages, isolated server and empty cache per pass."""

import json
import os
import re
import sys
import time
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory

import pymupdf
from chandra_four import client, settings
from chandra_scaling import app, blake3, modal


def active():
    return int(
        next(a for a in modal("app", "list") if a["description"] == app)["tasks"]
    )


def trial(pdf, executable, label):
    key = blake3(pdf.read_bytes()).hexdigest()[:16]
    path = "docs/" + key
    with ExitStack() as stack:
        api, log = client(stack, key, pdf=pdf, count=16, executable=executable)
        events = api(path + "/events")
        data = (json.loads(line[5:]) for line in events if line.startswith(b"data:"))
        assert next(data)["kind"] == "state"
        result = {"label": label, "binary": Path(executable).name}
        done = {}
        stream = ""
        start = time.monotonic()
        api(path + "/run", {"pages": list(range(1, 17))})
        if label == "preview":
            time.sleep(0.025)
            api(path + "/focus", {"page": 1, "preview": True})
        for event in data:
            elapsed = round(time.monotonic() - start, 3)
            kind = event["kind"]
            if kind == "tokens" and event["page"] == 1:
                result.setdefault("stream", elapsed)
                stream += event["text"]
                if len(re.sub(r"<[^>]*(?:>|$)", "", stream).strip()) >= 96:
                    result.setdefault("passage", elapsed)
            if kind == "pageDone":
                p = event["page"]
                assert not p["truncated"] and p["md"].strip()
                done[p["page"]] = p["md"]
                if p["page"] == 1:
                    result["visible"] = elapsed
            if kind == "pageFailed" or elapsed > 900:
                raise RuntimeError(f"trial failed at {elapsed} seconds ({kind})")
            if kind == "finished":
                result["total"] = elapsed
                break
        assert len(done) == 16
        trace = os.pread(log.fileno(), 1_000_000, 0).decode(errors="replace")
        result["healthMs"] = [
            int(n) for n in re.findall(r"benchmark warm (\d+)", trace)
        ]
        result["retries"] = trace.count("benchmark retry")
        result["hashes"] = [
            blake3(done[n].encode()).hexdigest()[:10] for n in sorted(done)
        ]
        print(json.dumps(result), flush=True)


if __name__ == "__main__":
    compare = sys.argv[1] in (
        "--warm-pair",
        "--reverse-pair",
        "--crossover",
        "--reverse",
        "--preview",
    )
    cold_only = sys.argv[1] == "--cold-only"
    resume = sys.argv[1] == "--resume-warm"
    if resume:
        executable = sys.argv[2]
        assert active()
    elif compare:
        before, after = sys.argv[2:]
        assert active()
    else:
        executable, idle = sys.argv[2:] if cold_only else sys.argv[1:]
        assert settings()["scaledown_window"] == int(idle)
        for _ in range(30):
            if not active():
                break
            time.sleep(10)
        else:
            raise RuntimeError("Chandra is still active")
    with TemporaryDirectory() as tmp, pymupdf.open() as doc:
        pdf = Path(tmp) / "synthetic.pdf"
        for i in range(16):
            page = doc.new_page()
            page.insert_text((50, 60), f"Section {i + 1}. Observing birds", fontsize=18)
            for j in range(5):
                page.insert_text(
                    (50, 110 + 100 * j),
                    f"Observation {i * 5 + j + 1}\nAt sunrise the first birds arrived at the shore. We counted {i + j + 1} small groups.\nThe tide rose slowly. Each group moved towards the reeds at the far end of the lake.",
                )
        doc.save(pdf, no_new_id=True)
        if sys.argv[1] == "--preview":
            trial(pdf, after, "preview")
            sys.exit(0)
        if sys.argv[1] in ("--crossover", "--reverse"):
            order = [
                ("updated", after),
                ("original", before),
                ("original", before),
                ("updated", after),
            ]
            if sys.argv[1] == "--reverse":
                order = [order[i] for i in (1, 0, 3, 2)]
            for label, binary in order:
                trial(pdf, binary, label)
            time.sleep(60)
            print(json.dumps({"activeAfter60": active()}), flush=True)
            trial(pdf, order[-1][1], "repeat")
            sys.exit(0)
        if compare:
            pair = [("original", before), ("updated", after)]
            if sys.argv[1] == "--reverse-pair":
                pair.reverse()
            for label, binary in pair:
                trial(pdf, binary, label)
            sys.exit(0)
        if not resume:
            trial(pdf, executable, "cold")
        if cold_only:
            sys.exit(0)
        trial(pdf, executable, "immediate")
        time.sleep(60)
        print(json.dumps({"activeAfter60": active()}), flush=True)
        trial(pdf, executable, "repeat")
