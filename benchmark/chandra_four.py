"""Run independent 16-request queues against the existing Chandra app."""

import argparse
import concurrent.futures
import json
import os
import socket
import subprocess
import tempfile
import time
import urllib.request
from contextlib import ExitStack
from pathlib import Path

from chandra_scaling import app, billing, binary, blake3, home, modal, now, out, save

function = app + "/Chandra.*"


def settings():
    return modal("function", "autoscaler", "settings", function)["current_settings"]


def cap(n):
    subprocess.run(
        [
            "modal",
            "function",
            "autoscaler",
            "update",
            function,
            "--max-containers",
            str(n),
        ],
        check=True,
        timeout=30,
    )
    assert settings()["max_containers"] == n


def client(stack, key, connection=None, *, pdf=None, count=160, engine="chandra", executable=binary):
    root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
    log = stack.enter_context(tempfile.TemporaryFile())  # noqa: SIM115
    docs = root / "docs"
    docs.mkdir()
    (docs / (key + ".pdf")).symlink_to(pdf or out / "source.pdf")
    (docs / (key + ".json")).write_text(
        json.dumps({"id": key, "name": "Scaling.pdf", "pages": count, "addedAt": 0})
    )
    config = ("ocr" if engine == "lightOn" else engine) + ".json"
    if connection is None:
        (root / config).symlink_to(home / config)
    else:
        (root / config).write_text(json.dumps(connection))
        (root / config).chmod(0o600)
    (root / "settings.json").write_text(
        json.dumps({"engine": engine, "outputDir": str(root)})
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
        if path.endswith("/events"):
            return stack.enter_context(urllib.request.urlopen(req, timeout=240))
        with urllib.request.urlopen(req, timeout=20) as res:
            return json.loads(res.read() or b"null")

    proc = subprocess.Popen(
        [executable],
        env=dict(
            os.environ,
            ASTER_HOME=str(root),
            ASTER_PORT=str(port),
            ASTER_BENCH_TRACE="1",
            ASTER_FAKE="0",
            ASTER_PREWARM="0",
        ),
        stdout=log,
        stderr=log,
    )
    stack.callback(proc.wait, 15)
    stack.callback(proc.terminate)
    for _ in range(100):
        assert proc.poll() is None
        try:
            assert (
                api("docs")[0]["done"] == 0 and api("settings")["engine"] == engine
            )
            return api, log
        except OSError:
            time.sleep(0.1)
    raise TimeoutError("startup")


def prepare_workers(count, app_id):
    """Bring up the workers together, removing the minimum before OCR starts."""
    command = [
        "modal",
        "function",
        "autoscaler",
        "update",
        function,
        "--min-containers",
    ]
    try:
        subprocess.run([*command, str(count)], check=True, timeout=20)
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            active = modal("container", "list", "--app-id", app_id)
            ready = sum(c["start_time"] != "Pending" for c in active)
            print(now(), ready, "started", flush=True)
            if ready == count:
                time.sleep(2)
                return
            time.sleep(1)
        raise TimeoutError("workers")
    finally:
        for _ in range(3):
            try:
                subprocess.run([*command, "0"], check=True, timeout=15)
                if not settings()["min_containers"]:
                    print("Minimum restored", flush=True)
                    break
            except subprocess.SubprocessError:
                continue
        else:
            raise RuntimeError("Check worker minimum")


def run(workers, full=False, prepare=False):
    if workers not in (4, 8):
        raise ValueError("Expected four or eight workers")
    # Each container accepts 16 model sequences plus four queued inputs.
    # 128 requests can fit on seven containers. Fill all eight for this trial.
    queues = 10 if full and workers == 8 else workers
    limit = queues * 16
    name = f"run-{limit}" + ("-prepared" if prepare else "")
    assert not (out / f"{name}.json").exists()
    key = blake3((out / "source.pdf").read_bytes()).hexdigest()[:16]
    assert all(
        json.loads((out / f"run-{n}.json").read_text())["id"] == key for n in [16, 32]
    )
    deployed = next(a for a in modal("app", "list") if a["description"] == app)
    assert int(deployed["tasks"]) == 0
    initial = settings()
    assert initial["max_containers"] in (2, 4) and initial["scaledown_window"] in (
        30,
        300,
    )
    with ExitStack() as stack:
        clients = [client(stack, key) for _ in range(queues)]
        pool = stack.enter_context(concurrent.futures.ThreadPoolExecutor(queues + 1))
        path = "docs/" + key
        save(f"{name}-before", billing())
        try:
            cap(workers)
            result = {
                "started": now(),
                "id": key,
                "limit": limit,
                "progress": [],
                "containers": [],
                "finished": False,
            }
            start = time.monotonic()
            if prepare:
                assert not settings()["min_containers"]
                prepare_workers(workers, deployed["app_id"])
                result["preparation"] = round(time.monotonic() - start, 3)
            jobs = [
                pool.submit(
                    api, path + "/run", {"pages": list(range(i + 1, 161, queues))}
                )
                for i, (api, _) in enumerate(clients)
            ]
            for job in jobs:
                job.result()
            poll = None
            next_poll = 0
            last = -1
            retried = set()
            result["workers"] = workers
            result["idleSeconds"] = initial["scaledown_window"]
            while True:
                docs = [api("docs")[0] for api, _ in clients]
                elapsed = round(time.monotonic() - start, 3)
                if poll and poll.done():
                    if not poll.exception():
                        result["containers"].append([elapsed, poll.result()])
                    poll = None
                if not poll and elapsed >= next_poll:
                    poll = pool.submit(
                        modal, "container", "list", "--app-id", deployed["app_id"]
                    )
                    next_poll = elapsed + 8
                done = sum(d["done"] for d in docs)
                complete = not any(d["running"] for d in docs)
                # An idle queue may have lost pages to an HTTP timeout.
                # Retry only the missing pages once, on the same clock.
                for i, (api, _) in enumerate(clients):
                    if docs[i]["running"] or i in retried:
                        continue
                    expected = set(range(i + 1, 161, queues))
                    if docs[i]["done"] == len(expected):
                        continue
                    missing = sorted(
                        expected.difference(p["page"] for p in api(path + "/pages"))
                    )
                    if missing:
                        retried.add(i)
                        result.setdefault("resubmitted", []).extend(missing)
                        api(path + "/run", {"pages": missing})
                        complete = False
                if last != done or complete:
                    last = done
                    result["progress"].append([elapsed, done])
                    traces = [
                        os.pread(log.fileno(), 1000000, 0).decode(errors="ignore")
                        for _, log in clients
                    ]
                    warm = [
                        int(line.split()[-1]) / 1000
                        for trace in traces
                        for line in trace.splitlines()
                        if "benchmark warm " in line
                    ]
                    result.update(
                        elapsed=elapsed,
                        warmup=warm,
                        retries=sum(t.count("benchmark retry") for t in traces),
                        failed=160 - done
                        if complete
                        else sum(d["failed"] for d in docs),
                    )
                    if complete:
                        result.update(
                            finished=True,
                            ended=now(),
                            pages=sorted(
                                [p for api, _ in clients for p in api(path + "/pages")],
                                key=lambda p: p["page"],
                            ),
                        )
                    save(name, result)
                    print(now(), elapsed, done, warm, result["retries"], flush=True)
                if complete:
                    break
                if elapsed > 720:
                    raise TimeoutError("trial")
                time.sleep(0.35)
            for _ in range(50):
                active = modal("container", "list", "--app-id", deployed["app_id"])
                print(now(), len(active), "containers", flush=True)
                if not active:
                    break
                time.sleep(10)
        finally:
            cap(initial["max_containers"])
            print("Restored cap", settings(), flush=True)
    for i in range(6):
        bill = billing()
        save(f"{name}-after", bill)
        print(now(), sum(float(r["cost"]) for r in bill), flush=True)
        if i < 5:
            time.sleep(12)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--workers", type=int, choices=(4, 8), default=4)
    parser.add_argument(
        "--full", action="store_true", help="Allow 160 requests for eight workers"
    )
    parser.add_argument("--prepare", action="store_true")
    args = parser.parse_args()
    run(args.workers, args.full, args.prepare)
