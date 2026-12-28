"""Benchmark the library with disposable documents and a loopback OCR server."""

import json
import subprocess
import tempfile
import time
import urllib.request
from pathlib import Path

import pymupdf
from reader import server, upload


def api(path, data=None, method="GET"):
    req = urllib.request.Request(
        url + "/api/" + path,
        json.dumps(data).encode() if data is not None else None,
        {"Content-Type": "application/json"},
        method=method,
    )
    with urllib.request.urlopen(req, timeout=30) as response:
        return json.loads(response.read() or "null")


def document(label):
    with pymupdf.open() as pdf:
        for n in range(4):
            page = pdf.new_page()
            page.insert_text(
                (50, 100), "Same first page" if n == 0 else f"{label} number {n}"
            )
        return upload(url, label + ".pdf", pdf.tobytes())["id"]


with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    with server(home) as url:
        api("engine", {"engine": "chandra"}, "POST")
        docs = [document("Alpha"), document("Beta")]
        at = int(time.time()) + 3
        t = time.monotonic()
        assert (
            api(
                "batch",
                {"ids": docs, "schedule": {"at": at, "engine": "chandra"}},
                "POST",
            )
            == 8
        )
        queued = round((time.monotonic() - t) * 1000, 2)
        assert len(api("batch")) == 2
        api("engine", {"engine": "surya"}, "POST")
    with server(home) as url:
        assert len(api("batch")) == 2
        time.sleep(max(0, at + 0.3 - time.time()))
        assert not list((home / "fake/cache/pages").glob("*/*/meta.json"))
        start = time.monotonic()
        api("engine", {"engine": "chandra"}, "POST")
        while api("batch"):
            assert time.monotonic() - start < 30
            time.sleep(0.05)
        assert [d["done"] for d in api("docs")] == [4, 4]
        run = round(1000 * (time.monotonic() - start))
        assert (
            api(
                "batch",
                {"ids": docs, "schedule": {"at": 0, "engine": "chandra"}},
                "POST",
            )
            == 0
        )
        for doc in docs:
            api(f"docs/{doc}/alternative", {"engine": "surya", "page": 2}, "POST")
        api(f"docs/{docs[0]}/pages/2", {"md": "Manual revision"}, "PUT")
        saved = api(
            f"docs/{docs[0]}/save",
            {"pages": [1, 4], "onlyDone": False, "chapter": "Backup"},
            "POST",
        )
        assert "Manual revision" in Path(saved["path"]).read_text()
        ui = json.loads(
            subprocess.run(
                ["node", "web/scripts/library.mjs", url, *docs],
                check=True,
                stdout=subprocess.PIPE,
            ).stdout
        )
        initial = api("storage")
        assert initial["unused"] == 0
        api(f"docs/{docs[1]}", method="DELETE")
        t = time.monotonic()
        preview = api("storage")
        scan = round((time.monotonic() - t) * 1000, 2)
        assert preview["unused"] > 0
        t = time.monotonic()
        result = api("storage", method="DELETE")
        cleanup = round((time.monotonic() - t) * 1000, 2)
        assert result["reclaimed"] == preview["unused"]
        assert result["bytes"] + preview["unused"] == initial["bytes"]
        assert result["entries"] == 5 and initial["entries"] == 9
        assert len(api(f"docs/{docs[0]}/pages")) == 4
        assert api(f"docs/{docs[0]}/pages/2")["md"] == "Manual revision"
        assert Path(saved["path"]).is_file()
        print(
            json.dumps(
                dict(
                    queueMs=queued,
                    runMs=run,
                    scanMs=scan,
                    cleanupMs=cleanup,
                    **ui,
                    **result,
                )
            )
        )
