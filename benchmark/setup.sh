#!/bin/sh
set -eu
cd "$(dirname "$0")"
[ -x .venv/bin/python ] || uv venv --python 3.12 .venv
uv pip install --python .venv/bin/python -r requirements.txt
bun install --frozen-lockfile
