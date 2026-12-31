#!/bin/sh
# Start Aster: fetch pdfium and build the UI and the server if needed,
# run the server in the background unless it is already running, then open
# http://localhost:7070. The server logs to ~/Library/Logs/aster.log.
# On Linux it runs as the systemd user service `aster` (made here the first
# time), which also starts it at login; it logs to ~/.local/state/aster/aster.log.
#
# A server started here whose binary has since been rebuilt is restarted.
# ASTER_PORT moves it; ASTER_NO_BROWSER=1 skips opening the browser;
# ASTER_HOME (passed on to the server) also takes the log and pid file.
#
# The UI and the server are rebuilt independently. A UI-only change builds the
# UI (Vite) and then serves it from web/dist on disk (ASTER_WEB_DIR), so it
# doesn't re-embed the UI into the binary and recompile it: about two seconds
# instead of ten. A Rust change rebuilds the binary, which embeds the current
# web/dist; that is the one-binary layout a shipped build has.
set -eu
cd "$(dirname "$0")"

PORT="${ASTER_PORT:-7070}"
URL="http://localhost:$PORT"
BIN="$PWD/target/release/aster"
if [ -n "${ASTER_HOME:-}" ]; then
  LOG="$ASTER_HOME/aster.log"
  PIDFILE="$ASTER_HOME/server.pid"
elif [ "$(uname -s)" = Linux ]; then
  LOG="$HOME/.local/state/aster/aster.log"
  PIDFILE="$HOME/.local/state/aster/server.pid"
else
  LOG="$HOME/Library/Logs/aster.log"
  PIDFILE="$HOME/Library/Application Support/aster/server.pid"
fi

up() { curl -fsS -o /dev/null --max-time 2 "http://127.0.0.1:$PORT/api/status" 2>/dev/null; }

sh scripts/fetch-pdfium.sh

# The UI: built when missing or older than its sources.
UI_STALE=0
if [ -d web ]; then
  if [ ! -f web/dist/index.html ]; then
    UI_STALE=1
  elif [ -n "$(find web/src web/index.html web/package.json web/bun.lock \
      web/svelte.config.js web/tsconfig.json web/tsconfig.node.json web/vite.config.ts \
      -newer web/dist/index.html -print -quit 2>/dev/null)" ]; then
    UI_STALE=1
  fi
  if [ "$UI_STALE" = 1 ]; then
    echo "Building the UI..." >&2
    (
      cd web
      if [ ! -d node_modules ] || [ bun.lock -nt node_modules ]; then
        bun install --frozen-lockfile --silent
      fi
      # Vite itself, not `npm run build`: npm adds about 0.13 s of its own.
      node_modules/.bin/vite build
    )
  fi
fi

# The binary: rebuilt when missing or older than the Rust sources.
RS_STALE=0
if [ ! -x "$BIN" ]; then
  RS_STALE=1
elif [ -n "$(find src Cargo.toml Cargo.lock build.rs .cargo/config.toml \
    ! -path src/api/tests.rs -newer "$BIN" -print -quit 2>/dev/null)" ]; then
  RS_STALE=1
fi

# A UI newer than the binary is served from disk instead of the binary's
# embedded copy (which a UI-only change leaves as it was).
WEB_DIR=""
if [ "$RS_STALE" = 1 ]; then
  # Cargo's stale build output, trimmed before the build rather than after, so it can't remove the new binary.
  sh scripts/trim-target.sh
  cargo build --release
elif [ -d web ] && [ -f web/dist/index.html ] && [ web/dist/index.html -nt "$BIN" ]; then
  WEB_DIR="$PWD/web/dist"
  echo "Serving the rebuilt UI from web/dist (no Rust rebuild)." >&2
fi

# Already running? Restart it if it is out of date.
LAUNCHD_JOB=""
SYSTEMD_UNIT=""
if [ "$PORT" = 7070 ] && [ -z "${ASTER_HOME:-}" ] && [ -z "${ASTER_FAKE:-}" ] && [ -z "${ASTER_PREWARM:-}" ]; then
  candidate="gui/$(id -u)/local.aster"
  if [ "$(uname -s)" = Linux ]; then
    sh scripts/install-service.sh
    SYSTEMD_UNIT="aster.service"
  elif launchctl print "$candidate" >/dev/null 2>&1; then
    LAUNCHD_JOB="$candidate"
  fi
fi

running=0
if up; then
  running=1
  restart=0
  if [ -f "$PIDFILE" ]; then
    # A rebuilt binary, or a rebuilt UI (served from disk, so the server has
    # to be told about it).
    if [ "$BIN" -nt "$PIDFILE" ]; then restart=1; fi
    if [ -n "$WEB_DIR" ] && [ web/dist/index.html -nt "$PIDFILE" ]; then restart=1; fi
  fi
  if [ "$restart" = 1 ]; then
    old_pid=$(cat "$PIDFILE" 2>/dev/null || true)
    echo "Restarting Aster (rebuilt)..." >&2
    if [ -n "$SYSTEMD_UNIT" ]; then
      systemctl --user restart "$SYSTEMD_UNIT"
      running=0
    elif [ -n "$LAUNCHD_JOB" ]; then
      launchctl kickstart -k "$LAUNCHD_JOB"
      i=0
      while ! up || [ "$(cat "$PIDFILE" 2>/dev/null || true)" = "$old_pid" ]; do
        if [ $i -ge 500 ]; then
          echo "Aster didn't restart; see $LOG" >&2
          exit 1
        fi
        sleep 0.02
        i=$((i + 1))
      done
    else
      kill "$old_pid" 2>/dev/null || true
      i=0
      while up; do
        if [ $i -ge 500 ]; then
          echo "Aster didn't stop; see $LOG" >&2
          exit 1
        fi
        sleep 0.02
        i=$((i + 1))
      done
      running=0
    fi
  fi
fi

if [ "$running" = 0 ]; then
  mkdir -p "$(dirname "$LOG")" "$(dirname "$PIDFILE")"
  if [ -n "$SYSTEMD_UNIT" ]; then
    # Does nothing when it was just restarted above.
    systemctl --user start "$SYSTEMD_UNIT"
  elif [ -n "$LAUNCHD_JOB" ]; then
    launchctl kickstart "$LAUNCHD_JOB"
  elif [ -n "$WEB_DIR" ]; then
    ASTER_WEB_DIR="$WEB_DIR" ASTER_PORT="$PORT" \
      nohup "$BIN" >>"$LOG" 2>&1 &
    echo $! >"$PIDFILE"
  else
    ASTER_PORT="$PORT" nohup "$BIN" >>"$LOG" 2>&1 &
    echo $! >"$PIDFILE"
  fi
  i=0
  while ! up; do
    if [ $i -ge 500 ]; then
      echo "Aster didn't start; see $LOG" >&2
      exit 1
    fi
    sleep 0.02
    i=$((i + 1))
  done
fi

if [ "${ASTER_NO_BROWSER:-}" != 1 ]; then
  if [ "$(uname -s)" = Linux ]; then
    xdg-open "$URL" >/dev/null 2>&1 || true
  else
    open -a "Google Chrome" "$URL"
  fi
fi
echo "Aster: $URL"
