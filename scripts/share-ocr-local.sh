#!/bin/sh
# Let another computer's Aster use the OCR models that run on this one (setup-ocr-local.sh).
#   sh scripts/share-ocr-local.sh [mac]     (a Mac reachable by `ssh mac`)
# Passes the models' ports (models/pins.json) on to this computer's Tailscale network only, encrypted and needing the key, and
# writes the connections on the Mac. Restart Aster there afterwards. Safe to run again.
# To stop sharing: sudo tailscale serve --tcp=8181 off (and the others).
set -eu
cd "$(dirname "$0")/.."
host="${1:-mac}"
home="${ASTER_LOCAL:-$HOME/.local/share/aster-local}"
[ -s "$home/key" ] || { echo "Run sh scripts/setup-ocr-local.sh first." >&2; exit 1; }
name=$(tailscale status --json | python3 -c 'import json, sys; print(json.load(sys.stdin)["Self"]["DNSName"].rstrip("."))')
python3 -c '
import json
for engine, pin in json.load(open("models/pins.json")).items(): print(engine, pin["PORT"], pin["FILE"])' |
while read -r engine port file; do
  systemctl --user -q is-enabled "aster-$engine.socket" 2>/dev/null || continue
  sudo tailscale serve --bg --tcp="$port" "tcp://127.0.0.1:$port" >/dev/null </dev/null
  # Through standard input, so the key is on no command line.
  printf '{"url":"http://%s:%s","key":"%s"}\n' "$name" "$port" "$(cat "$home/key")" |
    ssh "$host" "umask 077; cd 'Library/Application Support/aster' && cat >'$file.new' && mv '$file.new' '$file'"
  echo "$engine is shared with $host."
done
