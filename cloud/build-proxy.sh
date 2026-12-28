#!/bin/sh
# Cross-compile the Rust streaming proxy (cloud/proxy/aster-proxy) for Linux
# x86_64 Modal containers when its sources are newer than the binary.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
SRC="$HERE/proxy"
OUT="$SRC/aster-proxy"
TARGET="x86_64-unknown-linux-gnu"
BIN="$SRC/target/$TARGET/release/aster-proxy"

if [ -x "$OUT" ] && [ -z "$(find "$SRC/src" "$SRC/Cargo.toml" -newer "$OUT" 2>/dev/null | head -n 1)" ]; then
  exit 0
fi

echo "Building aster-proxy ($TARGET)..." >&2
(
  cd "$SRC"
  cargo zigbuild --release --target "${TARGET}.2.28"
)
cp "$BIN" "$OUT"
chmod +x "$OUT"
