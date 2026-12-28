"""Extract embedded text only. stdout is a JSON array, one string per page."""
import contextlib
import json
import shutil
import subprocess
import sys
from pathlib import Path


def extract(engine, path):
    if engine == "pdftotext":
        exe = shutil.which("pdftotext") or "/opt/homebrew/bin/pdftotext"
        text = subprocess.check_output([exe, "-enc", "UTF-8", path, "-"]).decode()
        return text.removesuffix("\f").split("\f")
    if engine == "pdfium":
        import pypdfium2 as pdfium

        pages = []
        with pdfium.PdfDocument(path) as doc:
            for page in doc:
                with contextlib.closing(page), contextlib.closing(page.get_textpage()) as text:
                    pages.append(text.get_text_bounded().replace("\r\n", "\n"))
        return pages
    if engine == "pymupdf4llm":
        import pymupdf4llm

        chunks = pymupdf4llm.to_markdown(str(path), page_chunks=True, ignore_images=True)
        return [chunk["text"] for chunk in chunks]
    raise ValueError("Unknown converter")


if __name__ == "__main__":
    with contextlib.redirect_stdout(sys.stderr):
        pages = extract(sys.argv[1], Path(sys.argv[2]).resolve())
    print(json.dumps([page.strip() for page in pages], ensure_ascii=False))
