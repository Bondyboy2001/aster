#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
command -v pdftotext >/dev/null || brew install poppler
[ -x .direct/bin/python ] || uv venv --python 3.12 .direct
uv pip install --python .direct/bin/python pymupdf==1.28.2 pymupdf4llm==0.0.27 pypdfium2==5.15.2
