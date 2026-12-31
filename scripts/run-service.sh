#!/bin/sh
# What the Linux service runs (see install-service.sh): the built server, logging to a file, with the UI from
# web/dist when that is newer than the binary. The pid file is how start.sh tells an out-of-date server.
set -eu
cd "$(dirname "$0")/.."
state="$HOME/.local/state/aster"
mkdir -p "$state"
if [ web/dist/index.html -nt target/release/aster ]; then
  export ASTER_WEB_DIR="$PWD/web/dist"
fi
echo $$ >"$state/server.pid"
exec target/release/aster >>"$state/aster.log" 2>&1
