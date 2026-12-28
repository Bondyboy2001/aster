"""Exercise review, history, local extraction and export in Chrome with no network OCR."""

import json
import subprocess
import tempfile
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
    with urllib.request.urlopen(req, timeout=20) as r:
        return json.loads(r.read() or "null")


with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    with server(home, prewarm=True) as url, pymupdf.open() as pdf:
        for text in (
            "Test one",
            "Test two",
            "This is an example of ordinary prose for testing the local reader without using any external model.",
        ):
            pdf.new_page().insert_text((50, 55), text)
        doc = upload(url, "Review.pdf", pdf.tobytes())["id"]
        path = f"docs/{doc}/"
        for n in (1, 2):
            api(path + "alternative", {"engine": "lightOn", "page": n}, "POST")
        api(path + "pages/2", {"md": "Manual $"}, "PUT")
    for f in (home / "fake/cache/pages").glob("*/*/page.md"):
        f.write_text("Original $")
    with server(home, prewarm=True) as url:
        assert api("prewarm") == [True, False]
        subprocess.run(["node", "web/scripts/remaining.mjs", url, doc], check=True)
    with server(home, prewarm=True) as url:
        assert api("prewarm") == [False, False]
        assert api(path + "index")["done"] == [1, 2, 3]
        assert any(v["md"] == "Original $" for v in api(path + "history/1"))
        assert "ordinary prose" in api(path + "pages/3/edit", method="DELETE")["md"]
