#!/bin/sh
# Linux: write and enable the systemd user service `aster`, so Aster starts at login. start.sh runs this;
# it does nothing when the service is already up to date.
set -eu
cd "$(dirname "$0")/.."
unit="$HOME/.config/systemd/user/aster.service"
new=$(mktemp)
trap 'rm -f "$new"' EXIT
cat >"$new" <<UNIT
[Unit]
Description=Aster (http://localhost:7070)

[Service]
ExecStart=/bin/sh "$PWD/scripts/run-service.sh"
Environment="PATH=$HOME/.local/bin:/usr/local/bin:/usr/bin"
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
UNIT
if ! cmp -s "$new" "$unit"; then
  mkdir -p "$(dirname "$unit")"
  cp "$new" "$unit"
  systemctl --user daemon-reload
fi
systemctl --user is-enabled --quiet aster.service || systemctl --user enable --quiet aster.service
