#!/bin/sh
# Every gate, parallelized across independent lanes (aster Rust, cloud/proxy,
# benchmark/native, cloud pytest, web) with per-lane content-hash skipping.
# Set ASTER_FORCE_CHECK=1 to bypass stamps and force every gate.
set -eu
cd "$(dirname "$0")"
# A package.json script on Bun's runtime: --bun overrides the tools' `#!/usr/bin/env node`.
js() { bun run --silent --bun "$@"; }

mkdir -p target
force="${ASTER_FORCE_CHECK:-0}"
root_stamp="target/.check-root.sha"
proxy_stamp="target/.check-proxy.sha"
bench_stamp="target/.check-bench.sha"
py_stamp="target/.check-py.sha"
web_stamp="target/.check-web.sha"

hash_paths() {
  find "$@" \( -name node_modules -o -name target -o -name dist -o -name .svelte-check -o -name __pycache__ -o -name '.DS_Store' \) -prune \
    -o -type f -print0 2>/dev/null | xargs -0 sha256sum | LC_ALL=C sort | sha256sum | awk '{print $1}'
}

root_sum=$(hash_paths src build.rs Cargo.toml Cargo.lock .cargo)
proxy_sum=$(hash_paths cloud/proxy/src cloud/proxy/Cargo.toml cloud/proxy/Cargo.lock)
bench_sum=$(hash_paths benchmark/native/src benchmark/native/Cargo.toml benchmark/native/Cargo.lock)
py_sum=$(hash_paths cloud/*.py)
web_sum=""
if [ -d web ]; then
  web_sum=$(hash_paths web/src web/package.json web/tsconfig.json web/tsconfig.node.json web/vite.config.ts web/bun.lock)
fi

logs=$(mktemp -d)
pids=""
cleanup() {
  for p in $pids; do
    pkill -P "$p" 2>/dev/null || true
    kill "$p" 2>/dev/null || true
  done
  rm -rf "$logs"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

run_rust_crate() {
  tag="$1"; manifest="$2"
  shift 2
  mflag=""
  [ -n "$manifest" ] && mflag="--manifest-path $manifest"
  # shellcheck disable=SC2086
  cargo fmt $mflag --check
  if command -v cargo-nextest >/dev/null 2>&1; then
    bins="$logs/$tag-bins.json"; meta="$logs/$tag-meta.json"
    # Build test binaries once and export metadata so nextest runs lock-free alongside clippy.
    # shellcheck disable=SC2086
    cargo nextest list $mflag --list-type binaries-only --message-format json --cargo-quiet >"$bins"
    # shellcheck disable=SC2086
    cargo metadata $mflag --format-version 1 --no-deps >"$meta"
    t1="$logs/$tag-clippy.log"; t2="$logs/$tag-test.log"
    # shellcheck disable=SC2086
    cargo clippy $mflag --quiet --all-targets -- -D warnings >"$t1" 2>&1 & p1=$!
    CARGO_WRAPPER_ACTIVE=1 cargo nextest run --binaries-metadata "$bins" --cargo-metadata "$meta" --no-fail-fast --status-level fail >"$t2" 2>&1 & p2=$!
    rc=0; wait "$p1" || rc=$?; wait "$p2" || rc=$?
    cat "$t1" "$t2"
    return "$rc"
  else
    # shellcheck disable=SC2086
    cargo test $mflag --quiet --no-run --lib --tests
    t1="$logs/$tag-clippy.log"; t2="$logs/$tag-test.log"
    # shellcheck disable=SC2086
    cargo clippy $mflag --quiet --all-targets -- -D warnings >"$t1" 2>&1 & p1=$!
    # shellcheck disable=SC2086
    CARGO_WRAPPER_ACTIVE=1 cargo test $mflag --quiet --lib --tests >"$t2" 2>&1 & p2=$!
    rc=0; wait "$p1" || rc=$?; wait "$p2" || rc=$?
    cat "$t1" "$t2"
    return "$rc"
  fi
}

p_root="" p_proxy="" p_bench="" p_py="" p_web=""
if [ "$force" != 1 ] && [ -s "$root_stamp" ] && [ "$(cat "$root_stamp")" = "$root_sum" ]; then
  echo "Reusing passed aster Rust checks (sources unchanged)." >"$logs/root.log"
else
  run_rust_crate root "" >"$logs/root.log" 2>&1 & p_root=$!; pids="$pids $p_root"
fi

if [ "$force" != 1 ] && [ -s "$proxy_stamp" ] && [ "$(cat "$proxy_stamp")" = "$proxy_sum" ]; then
  echo "Reusing passed cloud/proxy Rust checks (sources unchanged)." >"$logs/proxy.log"
else
  run_rust_crate proxy "cloud/proxy/Cargo.toml" >"$logs/proxy.log" 2>&1 & p_proxy=$!; pids="$pids $p_proxy"
fi

if [ "$force" != 1 ] && [ -s "$bench_stamp" ] && [ "$(cat "$bench_stamp")" = "$bench_sum" ]; then
  echo "Reusing passed benchmark/native Rust checks (sources unchanged)." >"$logs/bench.log"
else
  run_rust_crate bench "benchmark/native/Cargo.toml" >"$logs/bench.log" 2>&1 & p_bench=$!; pids="$pids $p_bench"
fi

if [ "$force" != 1 ] && [ -s "$py_stamp" ] && [ "$(cat "$py_stamp")" = "$py_sum" ]; then
  echo "Reusing passed cloud Python tests (sources unchanged)." >"$logs/py.log"
else
  # With only the adapter's own dependencies, on the containers' Python.
  PYTHONDONTWRITEBYTECODE=1 uv run -q --no-project --python 3.12 --with fastapi --with httpx \
    --with uvicorn --with pytest pytest -q -p no:cacheprovider cloud >"$logs/py.log" 2>&1 &
  p_py=$!; pids="$pids $p_py"
fi

if [ -d web ]; then
  if [ "$force" != 1 ] && [ -s "$web_stamp" ] && [ "$(cat "$web_stamp")" = "$web_sum" ]; then
    echo "Reusing passed web checks (sources unchanged)." >"$logs/web.log"
  else
    (
      t1="$logs/web-check.log"; t2="$logs/web-test.log"
      (cd web && bun run --silent check) >"$t1" 2>&1 & wp1=$!
      (cd web && js test) >"$t2" 2>&1 & wp2=$!
      wrc=0; wait "$wp1" || wrc=$?; wait "$wp2" || wrc=$?
      cat "$t1" "$t2"
      exit "$wrc"
    ) >"$logs/web.log" 2>&1 &
    p_web=$!; pids="$pids $p_web"
  fi
else
  : >"$logs/web.log"
fi

rc_root=0 rc_proxy=0 rc_bench=0 rc_py=0 rc_web=0
[ -n "$p_root" ]  && { wait "$p_root"  || rc_root=$?; }
[ -n "$p_proxy" ] && { wait "$p_proxy" || rc_proxy=$?; }
[ -n "$p_bench" ] && { wait "$p_bench" || rc_bench=$?; }
[ -n "$p_py" ]    && { wait "$p_py"    || rc_py=$?; }
[ -n "$p_web" ]   && { wait "$p_web"   || rc_web=$?; }
pids=""

cat "$logs/root.log" "$logs/proxy.log" "$logs/bench.log" "$logs/py.log" "$logs/web.log"

[ "$rc_root" -eq 0 ]  && [ -n "$p_root" ]  && printf '%s\n' "$root_sum"  >"$root_stamp"
[ "$rc_proxy" -eq 0 ] && [ -n "$p_proxy" ] && printf '%s\n' "$proxy_sum" >"$proxy_stamp"
[ "$rc_bench" -eq 0 ] && [ -n "$p_bench" ] && printf '%s\n' "$bench_sum" >"$bench_stamp"
[ "$rc_py" -eq 0 ]    && [ -n "$p_py" ]    && printf '%s\n' "$py_sum"    >"$py_stamp"
[ "$rc_web" -eq 0 ]   && [ -n "$p_web" ]   && printf '%s\n' "$web_sum"   >"$web_stamp"

if [ "$rc_root" -ne 0 ] || [ "$rc_proxy" -ne 0 ] || [ "$rc_bench" -ne 0 ] || [ "$rc_py" -ne 0 ] || [ "$rc_web" -ne 0 ]; then
  exit 1
fi
echo "All checks passed."
