"""Run an isolated empty-cache trial using the normal Aster OCR path."""

import os
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack

from chandra_four import client
from chandra_scaling import blake3, now, out, save


def run(seq, budget, deployed=False, repeat=False):
    name = f"tune-{seq}-{budget}" + ("-matched" if seq == 16 else "")
    key = blake3((out / "source.pdf").read_bytes()).hexdigest()[:16]
    if deployed:
        name = f"tune-live-{seq}-{budget}" + ("-repeat" * repeat)
    assert seq in (16, 32) and not (out / (name + ".json")).exists()
    conn = None
    if not deployed:
        conn = {"url": os.environ["TUNE_URL"], "key": sys.stdin.read()}
        assert (
            conn["url"].startswith("https://")
            and conn["url"].endswith(".modal.run")
            and conn["key"]
        )
    with ExitStack() as stack:
        clients = [
            client(stack, key, conn) for _ in range(1 if deployed else seq // 16)
        ]
        load = 0
        if conn:
            start = time.monotonic()
            print("Loading", name, now(), flush=True)
            while True:
                try:
                    with urllib.request.urlopen(
                        conn["url"] + "/health", timeout=600
                    ) as resp:
                        if resp.status == 200:
                            break
                except urllib.error.HTTPError as e:
                    if e.code != 503:
                        raise
                if time.monotonic() - start > 600:
                    raise TimeoutError("health")
                time.sleep(1)
            load = time.monotonic() - start
        print("Loaded", round(load, 2), flush=True)
        path = "docs/" + key
        result = {
            "id": key,
            "seq": seq,
            "budget": budget,
            "load": load,
            "started": now(),
            "progress": [],
        }
        start = time.monotonic()
        if deployed:
            clients[0][0](path + "/run", {"pages": list(range(1, 161))})
        else:
            # Five 32-page requests join the same job without triggering the
            # production 40-page threshold that dispatches to four replicas.
            with ThreadPoolExecutor(len(clients)) as pool:
                for first in range(1, 161, 32):
                    tasks = [
                        pool.submit(
                            api,
                            path + "/run",
                            {"pages": list(range(first + i, first + 32, len(clients)))},
                        )
                        for i, (api, _) in enumerate(clients)
                    ]
                    for task in tasks:
                        task.result()
        last = -1
        while True:
            docs = [api("docs")[0] for api, _ in clients]
            elapsed = round(time.monotonic() - start, 3)
            done = sum(d["done"] for d in docs)
            complete = not any(d["running"] for d in docs)
            if done != last or complete:
                result["progress"].append([elapsed, done])
                if done // 10 != last // 10 or complete:
                    print(name, elapsed, done, flush=True)
                last = done
                result.update(
                    elapsed=elapsed,
                    finished=complete,
                    failed=sum(d["failed"] for d in docs),
                    retries=sum(
                        os.pread(log.fileno(), 1000000, 0).count(b"benchmark retry")
                        for _, log in clients
                    ),
                )
                if complete:
                    result.update(
                        ended=now(),
                        failed=160 - done,
                        pages=sorted(
                            [p for api, _ in clients for p in api(path + "/pages")],
                            key=lambda p: p["page"],
                        ),
                    )
                save(name, result)
            if complete:
                break
            if elapsed > 600:
                raise TimeoutError("inference")
            time.sleep(0.35)


if __name__ == "__main__":
    run(
        int(sys.argv[1]),
        int(sys.argv[2]),
        "--deployed" in sys.argv,
        sys.argv.count("--repeat"),
    )
