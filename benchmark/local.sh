#!/bin/sh
# Run from the project root with the original graded studies available.
set -eu
out=$(mktemp -d)
echo "Local results in $out"
py=benchmark/.venv/bin/python
export ASTER_TEST_EMBEDDED=1
(cd web && bun run build) >"$out/build.txt" 2>&1
cargo build --release --offline
sh check.sh
for mode in 0 1; do
  ASTER_PREWARM=$mode cargo test --lib import_warms_only_the_selected_engine_once >"$out/prewarm-$mode.txt"
done
node web/scripts/metrics.mjs >"$out/metrics.json"
node web/scripts/review.mjs >"$out/review.jsonl"
"$py" benchmark/quality.py "$out"
bun benchmark/categories.ts "$out/review.jsonl" >"$out/categories.csv"
bun benchmark/presets.ts "$out/review.jsonl" >"$out/presets.jsonl"
"$py" benchmark/gaps.py >"$out/gaps.json"
"$py" benchmark/replay.py >"$out/original-rules.csv"
"$py" benchmark/replay.py "$out/review.jsonl" >"$out/replay.csv"
"$py" benchmark/joins.py "$out/review.jsonl" >"$out/joins.csv"
bun benchmark/pace.ts >"$out/pace.json"
bun benchmark/prefetch.ts >"$out/prefetch.jsonl"
for name in tools remaining library; do
  for i in 1 2 3; do "$py" "benchmark/$name.py"; done >"$out/$name.jsonl"
done
for batch in original-protocol original-repeat; do
  for i in 1 2 3; do ASTER_ORIGINAL_READER=1 "$py" benchmark/reader.py; done >"$out/$batch.jsonl"
done
for i in 1 2 3; do "$py" benchmark/reader.py; done >"$out/reader.jsonl"
"$py" benchmark/compare_local.py "$out"
"$py" benchmark/navigation.py "$out/reader.jsonl" >"$out/navigation.txt"
