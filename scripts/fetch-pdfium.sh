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
dest="resources/pdfium"
# The folder is synced between machines, so each system keeps its own library and stamp in it.
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    build="mac-arm64" lib="libpdfium.dylib" stamp=".release"
    sha256="52e94ca5aa8847934330daf3f8150c190682c5ca93831468794f8b90d4392e40" ;;
  Linux-x86_64)
    build="linux-x64" lib="libpdfium.so" stamp=".release-linux"
    sha256="1470e21b8b4a3b4ad7f85684e2da11d94f3b69a86d81dee11b9b6709d927ac1d" ;;
  *) echo "No pdfium build is pinned for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

if [ -s "$dest/$lib" ] && [ "$(cat "$dest/$stamp" 2>/dev/null)" = "$tag $sha256" ]; then
  exit 0
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "Fetching pdfium $tag..." >&2
curl -fsSL "https://github.com/bblanchon/pdfium-binaries/releases/download/$tag/pdfium-$build.tgz" -o "$tmp/pdfium.tgz"
got=$({ sha256sum "$tmp/pdfium.tgz" 2>/dev/null || shasum -a 256 "$tmp/pdfium.tgz"; } | cut -d' ' -f1)
if [ "$got" != "$sha256" ]; then
  echo "pdfium download has the wrong SHA-256 (got $got, want $sha256)" >&2
  exit 1
fi
tar -xzf "$tmp/pdfium.tgz" -C "$tmp" "lib/$lib"
mkdir -p "$dest"
mv "$tmp/lib/$lib" "$dest/$lib"
echo "$tag $sha256" > "$dest/$stamp"
