#!/bin/sh
# Linux with an NVIDIA card: run the OCR models on this computer, and connect Aster to them.
#   sh scripts/setup-ocr-local.sh [engine...]     (all unless named; the engines are the keys of models/pins.json)
# Installs into ~/.local/share/aster-local and downloads the weights: about 35 GB for all of them.
#
# Aster's requests reach a socket on 127.0.0.1 (the PORT in models/pins.json). The first one starts the model
# (scripts/ocr-local.py); after 5 minutes without one it is stopped, which frees the graphics card.
# To use them from another computer too: scripts/share-ocr-local.sh.
set -eu
cd "$(dirname "$0")/.."
home="${ASTER_LOCAL:-$HOME/.local/share/aster-local}"
units="$HOME/.config/systemd/user"
data="$HOME/.local/share/aster"
hub="${HF_HOME:-$HOME/.cache/huggingface}/hub"
pin() { python3 -c 'import json, sys; print(json.load(open("models/pins.json"))[sys.argv[1]].get(sys.argv[2], ""))' "$1" "$2"; }
all=$(python3 -c 'import json; print(*json.load(open("models/pins.json")))')
# shellcheck disable=SC2086
[ $# -gt 0 ] || set -- $all
for engine; do
  case " $all " in *" $engine "*) ;; *) echo "usage: sh scripts/setup-ocr-local.sh [$all]" >&2; exit 2 ;; esac
done
mkdir -p "$home" "$units" "$data"
[ -s "$home/key" ] || (umask 077; openssl rand -hex 24 >"$home/key")

# A Python environment of that name with those packages.
venv() {
  name="$1"
  shift
  [ -x "$home/$name/bin/python" ] || uv venv -q --python 3.12 "$home/$name"
  uv pip install -q --python "$home/$name/bin/python" "$@"
}
skip="--exclude *.png --exclude *.jpg --exclude *.pdf --exclude static/* --exclude assets/* --exclude .eval_results/*"
# shellcheck disable=SC2086
weights() { set -f;  "$home/vllm/bin/hf" download "$1" --revision "$2" $skip >/dev/null; set +f; }
api="fastapi httpx uvicorn"

venv vllm 'vllm==0.25.1'

for engine; do
  model=$(pin "$engine" MODEL)
  weights "$model" "$(pin "$engine" MODEL_REVISION)"
  # shellcheck disable=SC2086
  case "$engine" in
    mineru)
      venv vllm36 'vllm==0.36.0' 'transformers==5.23.0' 'mineru-vl-utils==2.1.2' $api ;;
  esac
  listen=$(pin "$engine" PORT)
  cat >"$units/aster-$engine.socket" <<UNIT
[Unit]
Description=$model for Aster (starts when asked)

[Socket]
ListenStream=127.0.0.1:$listen
TriggerLimitIntervalSec=0

[Install]
WantedBy=sockets.target
UNIT
  cat >"$units/aster-$engine.service" <<UNIT
[Unit]
Description=Passes Aster's requests to $model
StartLimitIntervalSec=0
# Ends with the server, so the next request starts both again.
BindsTo=aster-$engine-server.service
After=aster-$engine-server.service

[Service]
ExecStart=/usr/lib/systemd/systemd-socket-proxyd --exit-idle-time=5min 127.0.0.1:$((listen + 1))
UNIT
  cat >"$units/aster-$engine-server.service" <<UNIT
[Unit]
Description=$model on this computer
StopWhenUnneeded=yes
StartLimitIntervalSec=0

[Service]
Type=notify
NotifyAccess=all
ExecStart=/usr/bin/python3 "$PWD/scripts/ocr-local.py" $engine
# Everything else on the computer goes first.
Nice=10
CPUWeight=20
# It may wait for another model to finish.
TimeoutStartSec=30min
TimeoutStopSec=20
UNIT
  systemctl --user daemon-reload
  systemctl --user stop "aster-$engine.service" "aster-$engine-server.service" 2>/dev/null || true
  systemctl --user enable -q --now "aster-$engine.socket"

  # The first start compiles for this card (a minute or more); later ones reuse that.
  echo "Starting $model once..."
  i=0
  until curl -fs -m 300 -o /dev/null "http://127.0.0.1:$listen/health"; do
    i=$((i + 1))
    [ $i -lt 600 ] || { echo "$model didn't start; see journalctl --user -u aster-$engine-server" >&2; exit 1; }
    sleep 0.5
  done

  conf="$data/$(pin "$engine" FILE)"
  (umask 077; printf '{"url":"http://127.0.0.1:%s","key":"%s"}\n' "$listen" "$(cat "$home/key")" >"$conf.new")
  mv "$conf.new" "$conf"
  echo "$model is connected."
done
