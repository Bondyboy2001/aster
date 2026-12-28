"""Exercise the built reader tools on an isolated local model in Chrome."""

import os
import subprocess
import tempfile
from pathlib import Path

import pymupdf
from reader import server, upload

with (
    tempfile.TemporaryDirectory() as tmp,
    server(
        Path(tmp),
        executable=os.environ.get("ASTER_TEST_BINARY", "target/release/aster"),
    ) as url,
    pymupdf.open() as pdf,
):
    for i in range(4):
        page = pdf.new_page()
        page.insert_text((40, 60), f"Section {i + 1}")
        if i % 2:
            page.insert_text(
                (40, 100), "def square(n):\n    return n ** 2", fontname="cour"
            )
        else:
            page.insert_text(
                (40, 100),
                "A short passage of text for checking the local PDF reader before conversion begins.",
            )
    pdf.set_toc([[1, "First chapter", 1], [1, "Second chapter", 3]])
    doc = upload(url, "Tools.pdf", pdf.tobytes())
    subprocess.run(["node", "web/scripts/tools.mjs", url, doc["id"], tmp], check=True)
