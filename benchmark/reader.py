"""Run from the repo root after building the release binary and web/dist."""
import json
import os
import socket
import subprocess
import tempfile
import time
import urllib.request
from contextlib import contextmanager
from pathlib import Path

import pymupdf


@contextmanager
def server(home, *, prewarm=False, executable="target/release/aster"):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = dict(
        os.environ,
        HOME=str(home),
        ASTER_HOME=str(home),
        ASTER_FAKE="1",
        ASTER_PORT=str(port),
        ASTER_PREWARM="0",
        ASTER_WEB_DIR="web/dist",
    )
    if prewarm:
        env.pop("ASTER_PREWARM", None)
    if os.getenv("ASTER_TEST_EMBEDDED") == "1":
        env.pop("ASTER_WEB_DIR", None)
    proc = subprocess.Popen([executable], env=env, stdout=subprocess.DEVNULL)
    url = f"http://127.0.0.1:{port}"
    try:
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError("server exited")
            try:
                urllib.request.urlopen(url + "/api/status").close()
                break
            except OSError:
                time.sleep(0.1)
        else:
            raise TimeoutError("reader server did not start")
        yield url
    finally:
        proc.terminate()
        proc.wait()


def upload(url, name, data):
    req = urllib.request.Request(
        f"{url}/api/docs?name={name}", data, {"Content-Type": "application/pdf"}
    )
    with urllib.request.urlopen(req) as response:
        return json.load(response)


def seed(home):
    with server(home) as url:
        for size in (100, 500, 1000):
            with pymupdf.open() as pdf:
                for i in range(size):
                    pdf.new_page().insert_text((60, 100), f"Chapter {size} Section {i+1}")
                doc = upload(url, f"book{size}.pdf", pdf.tobytes())
        # One fake conversion gives us the current engine's cache namespace.
        api = url + "/api/docs/" + doc["id"]
        req = urllib.request.Request(
            api + "/run", b'{"pages":[1]}', {"Content-Type": "application/json"}
        )
        urllib.request.urlopen(req).close()
        for _ in range(100):
            if json.load(urllib.request.urlopen(api + "/pages/1")):
                break
            time.sleep(0.1)
    cache = home / "fake/cache"
    settings = next((cache / "pages").glob("*/*/meta.json")).parent.name
    boxes = [dict(line=i, end=i+1, box=[10, i*25, 980, i*25+20]) for i in range(36)]
    meta = json.dumps(dict(ms=1000, tokens=1200, truncated=False, boxes=boxes))
    for path in (cache / "keys").glob("*.json"):
        keys = json.loads(path.read_text())["keys"]
        assert len(set(keys)) == len(keys)
        for i, key in enumerate(keys, 1):
            folder = cache / "pages" / key / settings
            folder.mkdir(parents=True, exist_ok=True)
            (folder / "meta.json").write_text(meta)
            sentence = "For every positive integer n, the following identity holds over the real numbers. "
            text = f"# Section {i} of {len(keys)}\n\n" + (sentence * 2 + "\n\n") * 24
            (folder / "page.md").write_text(text)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        seed(home)
        with server(home) as base:
            upload(base, "start.pdf", Path("cloud/fixtures/maths-3p.pdf").read_bytes())
            (home / "notes").mkdir()
            subprocess.run(["node", "web/scripts/reader.mjs", base, tmp], check=True)


if __name__ == "__main__":
    main()
