#!/bin/sh
# Cargo never deletes stale build output: every dependency version ever built stays in deps/ and build/, so
# target/ only grows. This drops the debug incremental caches (only this project's own crates, seconds to remake)
# and examples, and empties any profile folder past its cap in GB, which costs one full rebuild of that profile the
# next time it's built. Release incremental caches stay, so rebuilds stay quick. Skipped while cargo (or a cargo
# plugin such as cargo-zigbuild) runs, so it can't pull files out from under a build.
#
# The same script is in orchid and rose (scripts/trim-target.sh); only the two settings below differ.
# Here it runs from start.sh just before a release build, never after, since the server runs from target/release.
target="$(dirname "$0")/../target"
caps="debug:3 release:3"

# Skipped while cargo is building or testing in this project, so nothing is pulled from under it. Builds elsewhere
# don't count: with several sessions at work one is nearly always running somewhere.
root=$(cd "$(dirname "$0")/.." && pwd -P)
for pid in $(pgrep '^cargo'); do
  lsof -a -p "$pid" -d cwd -Fn 2>/dev/null | grep -qE "^n$root(/|\$)" && exit 0
done
rm -rf "$target"/*/examples "$target"/*/*/examples
if command -v cargo-sweep >/dev/null 2>&1; then
  cargo-sweep sweep --time 7 "$root" >/dev/null 2>&1 || true
fi
# Incremental caches nothing has built into for a day.
[ -d "$target/debug/incremental" ] && find "$target/debug/incremental" -mindepth 1 -maxdepth 1 -mtime +0 -exec rm -rf {} +
for c in $caps; do
  dir="$target/${c%%:*}"
  [ -d "$dir" ] || continue
  # Keep a profile something is running from (a server started from target/release), so its binary stays put.
  [ -n "$(lsof -t +D "$dir" 2>/dev/null)" ] && continue  # by output: macOS lsof can exit 1 even when it finds one
  kb=$(du -sk "$dir" 2>/dev/null | cut -f1)
  [ "${kb:-0}" -gt $((${c##*:} * 1000000)) ] && rm -rf "$dir"
done
# The proxy's and the benchmark's own build folders, which are cheap to remake.
for extra in cloud/proxy/target benchmark/native/target; do
  kb=$(du -sk "$root/$extra" 2>/dev/null | cut -f1)
  [ "${kb:-0}" -gt 1000000 ] && rm -rf "$root/$extra"
done
exit 0
