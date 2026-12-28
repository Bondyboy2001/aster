# Aster local regression review · 17 December 2026

The original comparison is the [16 December reader and OCR study](../2026-12-16-replay.md), before the priority work. Its build log, raw runs and scores survived. I found no runnable pre-P0 build in this checkout. This is a historical comparison, so a timing difference alone cannot establish its cause. For new features with no original timing, the tables use the [first document tools benchmarks](../2026-12-17-tools.md) or [first library benchmarks](../2026-12-17-p2.md), explicitly marked below.

## What remains

1. **Save latency warrants investigation first.** All three full-save medians rose in both batches of the original protocol. The 100-page result has the clearest separation, with 8–10 ms previously versus 11–29 ms now. For 1,000 pages the median went from 43 to 58.5 ms and the maximum from 85 to 123 ms. The longer navigation test produced 35 ms for the same size. Ten-page saves were also slower, especially in the second batch. Every saved heading was correct. These measurements cannot distinguish disk contention, load or a code change.
2. **500-page opening is inconsistent.** The median rose from 95 to 118.5 ms, with original-protocol batch medians of 114 and 136 ms. The extended run gave 92 ms. The 100- and 1,000-page medians improved. The data do not show a general scaling regression.
3. **Retained JavaScript memory grew modestly at every size.** Median increases were 46.9, 23.9 and 39.5 decimal kB. Even the lowest new measurements exceeded the respective prior maxima. Opening fetched exactly the same decoded page and index bytes. The [original](build-before.txt) and [current](build-after.txt) Vite logs show total emitted JavaScript up 38.65 kB (+3.3%) and CSS up 5.09 kB (+7.9%). These totals cover all listed chunks before compression, including lazy ones.
4. **Navigation improved overall.** The 500-page median random jump was 29 ms versus the original 32 ms. A 109 ms jump and a 78 ms adjacent turn still occurred. Across all sizes, [135 additional nonadjacent jumps](reader.jsonl) had a median of 11.2 ms and p95 of 12.7 ms from Enter until the correct Markdown heading entered the DOM. That excludes Playwright polling, PDF canvas completion and physical display refresh. Use only the locator timings below for historical comparisons.

### Original reader protocol

Medians in ms except retained main-thread JS heap in decimal MB. Three [baseline trials](../2026-12-16-reader.jsonl) per size versus six current trials in [batch one](original-protocol.jsonl) and [batch two](original-repeat.jsonl). Each trial opens a synthetic cached book, jumps to the last page, midpoint and page 10, then advances to 15. Timings pool each type of move. The separate extended test makes 12 more jumps before saving. See [comparison with ranges and batch medians](comparison.csv).

| Pages | Open | Random | Next | Save 11–20 | Save all | Heap MB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 137 → 120.5 | 33 → 29.5 | 28 → 8 | 10 → 15 | 9 → 14 | 0.955 → 1.002 |
| 500 | 95 → 118.5 | 32 → 29 | 28 → 7 | 9 → 15.5 | 22 → 28.5 | 1.404 → 1.428 |
| 1,000 | 115 → 107 | 31 → 30 | 28 → 7 | 9 → 17 | 43 → 58.5 | 1.875 → 1.914 |

## Quality and workflow coverage

The original 20-item ranking determines the numbering here. The previous implementation summary combined some items and omitted others. A feature listed as an experiment below has no corresponding end-to-end control in the current app.

### P0

| Rank | Feature | Local evidence |
| --- | --- | --- |
| 1 | Model selection and routing | Chandra is recommended. Auto makes one up-front choice per page. It used Chandra on 55/150 controlled and 22/36 published pages. The proposed Fast and Economy presets are absent. |
| 2 | Quality checks | On-demand Check caught 2,030/2,861 controlled reads carrying an evaluator issue, including 10/10 Surya reads versus 0/10 with the old checks. 831 were missed, including 273 OCRia and 170 Unlimited. Continuous validation and a dedicated review filter are absent. |
| 3 | Compare and accept | 211 ms median versus 218 ms at introduction. A replacement survived reload with a separate model cache entry. This includes a simulated read. |
| 4 | Cross-page reconstruction | For three known Python splits across three passes, matching syntax trees increased from 3 to 9 for Chandra, 0 to 9 for Surya and 0 to 6 for OXR. The six other engines produced no matching candidates. This checks approved fenced code joins, without testing general prose reconstruction. |
| 5 | Smart second pass | No automatic retry of flagged pages. In an offline experiment, replacing flagged Surya outputs with archived Chandra reads used 10 extra reads per 450 controlled and 21 per 108 published. It scored 98.84 and 90.32, respectively. This improves Surya alone, but trails Auto on published pages by 3.88 points. |

[Original rule replay](original-rules.csv) reproduced every row of the [450-row baseline](../2026-12-16-replay.csv) byte for byte. The [current routing replay](replay.csv) matched all 162 previously recorded single-engine and Auto configurations. Both use the same 5,022 archived attempts, including three missing OXR results. The nine represented engines exclude GLM-OCR and Nanonets. No fresh model performance, billing or human review time was measured.

| Strategy | Controlled /100 | Published /100 |
| --- | ---: | ---: |
| Original installation default, LightOnOCR | 81.52 | 77.87 |
| Surya | 98.28 | 89.77 |
| Chandra | 98.66 | 94.24 |
| Original Surya → Chandra font rule | 98.50 | 94.20 |
| Current Auto | 98.77 | 94.20 |

**Routing tradeoffs.** Auto trails Chandra by 0.046 points on the published set. In [controlled categories](categories.csv), Auto trails the unchanged installation default on tables by 3.125 points and derivations by 2.234. These differences describe switching models, not deterioration of the same engine. Each category uses the study weights for the metrics available in that subset. The scores do not average directly to the full study result. Only one paper and one textbook were in the published set. The checker was refined on these examples. Published flags have no equivalent evaluator labels, and a matching flag at page level need not identify the same error.

### P1

| Rank | Feature | Local evidence |
| --- | --- | --- |
| 6 | Chapter export | 59 ms versus 59 ms at introduction. Two notes verified in order with an approved code join and indentation. |
| 7 | Document search | 31 ms versus 29 ms. A unique term returned the correct fourth page. A separate in-memory search across each study took 2 ms per study. |
| 8 | ETA and cost | On one historical pair of 500-page restores, absolute timing error fell from 60.7 to 2.46 seconds. Estimated active cost changed from $0.287 to $0.209 assuming four workers. Cost accuracy is unverified. |
| 9 | Region OCR | 216 ms versus 220 ms with simulated responses. Reading the selected crop preserved the original page. |
| 10 | Page overview and quality map | Check lists flagged pages. The four-page check took 59 ms versus 62 ms. No page map is available to time. |
| 11 | PDF text fast path | No conversion bypass. PDF.js returned nonempty text for 140/150 and 36/36 pages. Grading raw text as Markdown scored 28.92 and 49.95. This tests unformatted text only. |
| 12 | Version history | Per-model readings and the accepted choice persist. The export probe found one original cached variant after editing. There is no chronological history for successive reads of the same model. |
| 13 | Automatic document cleanup | A three-page export retained all three synthetic repeated headers and all three footers. No automatic removal control. |
| 14 | Configurable prewarming | The existing ASTER_PREWARM environment switch passed both modes on local fake endpoints. Two imports produced one health request per selected engine when enabled and zero when disabled. No settings UI or real cold-start measurement. |
| 15 | Source-page links | Zero PDF page anchors in a three-page default export. Templates support the filename and page range, without automatic links per page. |

Workflow medians combine [three runs](tools.jsonl) and [four repeats](tools-repeat.jsonl) against a temporary four-page PDF. Auto classification took 91 ms versus 90 ms at introduction and conversion took 1,834 ms versus 1,846 ms. One conversion took 3,826 ms and one export took 110 ms. Neither spike persisted across repeats. Additional evidence includes [review counts](review.jsonl), [join checks](joins.csv), [ETA replay](pace.json), [experimental scores and export checks](gaps.json), [prewarm off](prewarm-0.txt) and [prewarm on](prewarm-1.txt).

### P2

| Rank | Feature | Local evidence |
| --- | --- | --- |
| 16 | Batch and scheduling | Eight pages queued in 0.63 ms versus 1.04 ms at introduction. Completion took 1,651 versus 1,630 ms with fake OCR and polling. Restart, model gating, cancellation and zero-work resubmission passed. |
| 17 | Adaptive prefetch | Chrome fetched page 18 by the time it settled on page 15 in all nine extended runs. A simulated fast forward trace increased ready hits from 0 to 95/100 with 102 → 104 requests. On reversal, 1 → 92 hits with 102 → 106 requests. Scattered jumps remained 0 hits and 300 requests. Peak window grew from three to five pages. Typing can hold one more cached destination. |
| 18 | Cache controls | Scan 0.98 versus 1.18 ms. Cleanup 1.79 versus 2.45 ms. All four orphan variants were removed, leaving five live variants and preserving edits and saved notes. Only nine small variants were tested. |
| 19 | Custom templates | 58 versus 59 ms for four pages. A named template survived reload and the exported note contained the expected fields and content. |
| 20 | Personal dataset | 857 versus 1,965 ms for scoring four cached readings on two references. Original text scored 100 despite a manual edit. Small fixture and grader startup dominate this measurement. |

[Three library trials](library.jsonl) used loopback fake OCR with temporary homes. The [prefetch simulation](prefetch.jsonl) assumes a page change every 30 ms and 75 ms per fetch. It describes an artificial workload, separate from Chrome timings.

## Verification and reproduction

The release build and project checks passed. Rust 213, proxy 9, Python 36 and web 102 tests passed. Three Rust tests were ignored and the Python suite printed one dependency deprecation warning. No live OCR, user-library writes or cache removals were needed.

From the repository root with the archived graded studies, benchmark environment, Chrome and web dependencies installed, run the following. Use a new output directory to keep the historical results intact.

```sh
set -e
out=$(mktemp -d)
py=benchmark/.venv/bin/python
(cd web && bun run build)
cargo build --release
node web/scripts/review.mjs > "$out/review.jsonl"
"$py" benchmark/replay.py > "$out/original-rules.csv"
cmp docs/notes/2026-12-16-replay.csv "$out/original-rules.csv"
"$py" benchmark/replay.py "$out/review.jsonl" > "$out/replay.csv"
"$py" benchmark/joins.py "$out/review.jsonl" > "$out/joins.csv"
"$py" benchmark/gaps.py > "$out/gaps.json"
bun benchmark/categories.ts "$out/review.jsonl" > "$out/categories.csv"
bun benchmark/pace.ts > "$out/pace.json"
bun benchmark/prefetch.ts > "$out/prefetch.jsonl"
for i in 1 2 3 4 5 6 7; do "$py" benchmark/tools.py; done > "$out/tools.jsonl"
for i in 1 2 3; do "$py" benchmark/library.py; done > "$out/library.jsonl"
for i in 1 2 3; do "$py" benchmark/reader.py; done > "$out/reader.jsonl"
"$py" benchmark/navigation.py "$out/reader.jsonl"
for i in 1 2 3 4 5 6; do ASTER_ORIGINAL_READER=1 "$py" benchmark/reader.py; done > "$out/original-protocol.jsonl"
for mode in 0 1; do ASTER_PREWARM=$mode cargo test --lib import_warms_only_the_selected_engine_once; done
sh check.sh
```
