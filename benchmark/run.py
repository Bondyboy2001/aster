"""Run all saved Aster connections against a controlled PDF, in disposable server homes."""

import concurrent.futures
import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from datetime import UTC, datetime
from pathlib import Path

from blake3 import blake3

home = Path(
    os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
)
base = home / "benchmark" / os.environ.get("ASTER_SUITE", "v2")
binary = Path(__file__).resolve().parents[1] / "target/release/aster"
pdf = base / "source.pdf"
key = blake3(pdf.read_bytes()).hexdigest()[:16]
pages = [s["page"] for s in json.loads((base / "source.json").read_text())]
pins = json.loads((Path(__file__).resolve().parents[1] / "models/pins.json").read_text())
# The engines named, or all; three passes unless ASTER_TRIALS says otherwise.
engines = sys.argv[1:] or list(pins)
trials = int(os.environ.get("ASTER_TRIALS", "3"))


def store(file, data):
    tmp = file.with_suffix(".tmp")
    tmp.write_text(json.dumps(data))
    tmp.replace(file)


def run(engine):
    for trial in range(1, trials + 1):
        file = base / f"{engine}-{trial}.json"
        if file.exists():
            previous = json.loads(file.read_text())
            if previous["id"] != key:
                raise ValueError(
                    "Different source PDF. Archive previous results before running."
                )
            if previous.get("finished"):
                continue
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryFile() as log:
            folder = Path(tmp)
            docs = folder / "docs"
            docs.mkdir()
            (docs / (key + ".pdf")).symlink_to(pdf)
            store(
                docs / (key + ".json"),
                {"id": key, "name": "Benchmark.pdf", "pages": len(pages), "addedAt": 0},
            )
            config = pins[engine]["FILE"]
            if not (home / config).exists():
                raise ValueError(f"{engine} is not configured")
            (folder / config).symlink_to(home / config)
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                port = s.getsockname()[1]

            def api(path, data=None, port=port):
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
                ),
                stdout=log,
                stderr=log,
            )
            try:
                for _ in range(100):
                    if proc.poll() is not None:
                        raise RuntimeError("Server startup failed")
                    try:
                        api("docs")
                        break
                    except OSError:
                        time.sleep(0.1)
                api("engine", {"engine": engine})
                started = datetime.now(UTC).isoformat()
                start = time.monotonic()
                api("docs/" + key + "/run", {"pages": pages})
                last = -1
                while True:
                    doc = api("docs")[0]
                    elapsed = time.monotonic() - start
                    if not doc["running"] or doc["done"] != last:
                        output = api("docs/" + key + "/pages")
                        trace = os.pread(log.fileno(), 1000000, 0).decode(
                            errors="ignore"
                        )
                        warm = re.findall(r"benchmark warm (\d+)", trace)
                        rows = [
                            {
                                k: p[k]
                                for k in [
                                    "page",
                                    "md",
                                    "ms",
                                    "truncated",
                                    "boxes",
                                    "tokens",
                                ]
                            }
                            for p in output
                        ]
                        result = {
                            "id": key,
                            "engine": engine,
                            "trial": trial,
                            "started": started,
                            "elapsed": round(elapsed, 3),
                            "warmup": int(warm[0]) / 1000 if warm else None,
                            "retries": trace.count("benchmark retry"),
                            "pages": rows,
                            "failed": doc["failed"]
                            if doc["running"]
                            else len(pages) - len(rows),
                            "finished": not doc["running"],
                        }
                        store(file, result)
                        last = doc["done"]
                        print(
                            engine,
                            trial,
                            last,
                            doc["failed"],
                            round(elapsed, 1),
                            flush=True,
                        )
                    if not doc["running"]:
                        break
                    if elapsed > 3600:
                        raise TimeoutError(engine)
                    time.sleep(0.75)
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


if __name__ == "__main__":
    with concurrent.futures.ThreadPoolExecutor(len(engines)) as pool:
        futures = [pool.submit(run, e) for e in engines]
        for f in concurrent.futures.as_completed(futures):
            f.result()
