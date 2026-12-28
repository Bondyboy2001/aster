#!/bin/sh
# Fetch the pdfium library Aster renders PDF pages with, from a pinned
# bblanchon/pdfium-binaries release, into resources/pdfium/ (git-ignored).
# Safe to run again: it does nothing once the library is there.
#
# The release must match the `pdfium_*` feature of the pdfium-render crate
# (7881 here). Bump the tag, the hash and that feature together.
set -eu
cd "$(dirname "$0")/.."

tag="chromium/7881"
sha256="52e94ca5aa8847934330daf3f8150c190682c5ca93831468794f8b90d4392e40"
dest="resources/pdfium"

if [ -s "$dest/libpdfium.dylib" ] && [ "$(cat "$dest/.release" 2>/dev/null)" = "$tag $sha256" ]; then
  exit 0
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "Fetching pdfium $tag..." >&2
curl -fsSL "https://github.com/bblanchon/pdfium-binaries/releases/download/$tag/pdfium-mac-arm64.tgz" -o "$tmp/pdfium.tgz"
got=$(shasum -a 256 "$tmp/pdfium.tgz" | cut -d' ' -f1)
if [ "$got" != "$sha256" ]; then
  echo "pdfium download has the wrong SHA-256 (got $got, want $sha256)" >&2
  exit 1
fi
tar -xzf "$tmp/pdfium.tgz" -C "$tmp" lib/libpdfium.dylib
mkdir -p "$dest"
mv "$tmp/lib/libpdfium.dylib" "$dest/libpdfium.dylib"
echo "$tag $sha256" > "$dest/.release"
