# Aster local regression and quality report

17 December 2026 · macOS arm64 · release binary · Google Chrome

## Results

All **816 previously missed readings** were flagged. On the controlled set the checker went from 2,045 to 2,861 detections among 2,861 readings with evaluator issues. The 1,189 readings without evaluator issues remained unflagged. The checker also passed all 150 clean reference texts. The new checks use PDF text, layout and the reading itself. The [frozen list](previous-misses.csv) and evaluator labels are kept outside the runtime checker and joined to the results for the audit.

**Important limit.** These rules were developed on this corpus. The result measures whether a problematic page got at least one warning. It does not prove that the warning identifies every defect or that the OCR text was corrected. On the unlabeled published set, warnings rose from 551 to 598 of 972 attempts. Those 47 extra flagged readings need human review before claiming better accuracy there.

**The main gains were in personal scoring, Auto and book saves.** Four cached reads against two personal references took 254 ms, down from 2,453 ms on the previous build and 1,965 ms when introduced. Four-page classification fell from 107 to 67 ms, below its initial 90 ms. Both raw JavaScript and CSS totals are below the pre-P0 build. Ten-page saves returned to 9 ms on the two larger books. Saving 1,000 pages fell from 43 to 22.5 ms.

**Remaining differences.** Opening 500 pages took 105.5 versus 95 ms, with current times ranging from 76 to 124 ms. In the 100-page case the ten-page save took 11.5 versus 10 ms and the incremental heap rose by 11,792 bytes. These increases are small but remain in the measured medians. Against first-release workflows, checking four pages took 64 versus 62 ms, queue completion 1,636 versus 1,630 ms, scanning nine variants 2.29 versus 1.18 ms, deleting four variants 3.71 versus 2.45 ms and template export 62 versus 59 ms. The scan and cleanup samples span both faster and slower times than the original. These small fixtures and historical baseline cannot establish the cause of a difference.

## Original reader baseline

Each cell shows the [original median](../2026-12-16-reader.jsonl) → final median. Times in ms, incremental heap in decimal MB. The original executable was unavailable, so the timing comparison is historical. Six current trials per size in [batch one](original-protocol.jsonl) and [batch two](original-repeat.jsonl) versus three originally. The separate [previous build](../2026-12-17-complete/README.md) includes both disk-pressure and recovery trials.

| Pages | Open | Random jump | Next | Save pages 11–20 | Save all | JS heap MB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 137 → 108 | 33 → 30 | 28 → 5 | 10 → 11.5 | 9 → 9 | 0.955 → 0.967 |
| 500 | 95 → 105.5 | 32 → 30 | 28 → 5 | 9 → 9 | 22 → 14.5 | 1.404 → 1.358 |
| 1,000 | 115 → 98.5 | 31 → 30 | 28 → 5 | 9 → 9 | 43 → 22.5 | 1.875 → 1.835 |

The benchmark opens a cached synthetic book, jumps to the last page, midpoint and page 10, and advances to 15. Each move ends at the correct Markdown heading. Medians pool moves of the same kind. Saved headings were verified in sequence. Opening decoded the same page and index bytes as the original at each size. Retained heap measures the main-thread change after garbage collection from an open starter PDF, excluding worker and native memory. It is sensitive to which modules were loaded before that first measurement.

[Ranges and batch medians](comparison.csv) include a separate [extended run](reader.jsonl). Its 135 nonadjacent jumps took 9.40 ms median and 18.90 ms p95 from Enter to the matching DOM heading. These measurements exclude locator polling, PDF canvas completion and display refresh. They have no original equivalent. [Navigation by size](navigation.txt)

Short exports avoid spawning worker threads for small ranges and skip unnecessary figure handling. The server still calls sync_all before reporting a new note saved. Only name collisions retry with a new filename. A disk write failure now returns its error immediately. In a separate [36-pair disk comparison](save-latency.jsonl), ten-page exports took 8.71 ms median. Interleaved standalone 40 kB writes with a full disk flush took 6.37 ms. The operations are not identical, and their difference cannot isolate application overhead.

## Quality checks and routing

| Defect group | Previously missed | Now flagged |
| --- | ---: | ---: |
| Derivations | 240 | 240 |
| Degraded scans | 204 | 204 |
| Matrices and integrals | 191 | 191 |
| Figures | 86 | 86 |
| Tables | 58 | 58 |
| Mixed layouts | 37 | 37 |

[Per-reading audit](recovered.csv) matches engine, trial and page and lists the original issue alongside the new warning. [Summary](quality.json) and [browser replay](review.jsonl) cover the two studies. New checks compare title and section sizes, numeric cells and column counts, merged table headings, equation steps and missing captioned images. On scans they look for flattened numbered sections and bare pseudocode. Heading levels may shift together without triggering a warning.

The [original 450 strategies](original-rules.csv) reproduced the [historical CSV](../2026-12-16-replay.csv) byte for byte. The 5,022 attempts include three missing OXR results. Nine engines have archived outputs. GLM-OCR and Nanonets do not. The studies use different weights. Reported scores are out of 100. They describe OCR quality separately from detection recall. [Current routing](gaps.json) uses the model for each page. [Legacy strategies](replay.csv) include the previous two-engine Auto policy.

| Strategy | Controlled | Published |
| --- | ---: | ---: |
| Original default, LightOnOCR | 81.52 | 77.87 |
| Original Surya → Chandra font rule | 98.50 | 94.20 |
| Fast, Surya | 98.28 | 89.77 |
| Quality, Chandra | 98.66 | 94.24 |
| Economy, Indra if all engines are connected | 63.14 | 67.57 |
| Auto, unchanged from preceding release | 99.27 | 94.59 |
| Surya with selective Chandra retries | 98.84 | 90.32 |
| Approved PDF text then Auto | 99.27 | 94.60 |

## Workflows by priority

The original app lacked these controls. Where available, timing cells show the [first tool measurements](../2026-12-17-tools.md) or [first library measurements](../2026-12-17-p2.md) → current median in ms. Single values are current medians. Three trials per workflow. See [all ranges](workflows.csv), [tools](tools.jsonl), [review and history](remaining.jsonl), and [library](library.jsonl). OCR responses came from fixtures on loopback.

| Priority | Feature | Local evidence |
| --- | --- | --- |
| P0 1 | Routing | Classification 90 → 67, conversion 1846 → 1828. The preceding build took 107 ms to classify. Reuse of up to four page previews overlaps local layout extraction with opening tools. All presets exercised. [Costs](presets.jsonl) are estimates. [Tables and derivations](categories.csv) retained 100. |
| P0 2 | Continuous checks | 816/816 recovered. Live badge and review filter verified. |
| P0 3 | Compare | 218 → 215. Accepted variant persisted after reload. |
| P0 4 | Code and paragraph joins | [Syntax matches](joins.csv) improved from 3 to 9 for Chandra, 0 to 9 for Surya and 0 to 6 for OXR. Paragraph tests cover joins, dehyphenation and missing pages. |
| P0 5 | Second pass | 1831. Edited page skipped. Replay accepted 10 of 10 controlled and 6 of 24 published alternatives. |
| P1 6 | Chapter export | 59 → 57. Two notes, correct order and indentation. |
| P1 7 | Search | 29 → 27. Correct fourth page. |
| P1 8 | ETA | [One 500-page pair](pace.json) reduced absolute error from 60.73 to 2.46 seconds. |
| P1 9 | Region reading | 220 → 215. The full reading remained intact. |
| P1 10 | Quality map | Check 62 → 64, three-page map 77. |
| P1 11 | PDF text | 52. No model calls on the sample prose. Eligible on 0/150 controlled and 1/36 published pages. |
| P1 12 | History | Restore 53. Earlier Markdown persisted across restart. Figure binaries are outside history. |
| P1 13 | Cleanup | Export 59. All six repeated header and footer lines removed. Stored originals preserved. |
| P1 14 | Prewarming | Preference retained after restart. Import tests passed [off](prewarm-0.txt) and [on](prewarm-1.txt). |
| P1 15 | Source links | Three correct PDF anchors in the same export, zero by default. |
| P2 16 | Scheduling | Queue 1.04 → 0.61, completion 1630 → 1636. Restart, model gating, cancellation and empty resubmission verified. Includes fake OCR and polling. |
| P2 17 | Prefetch | Page 18 prefetched at page 15. [Simulation](prefetch.jsonl) improved forward hits from 0 to 95 and reverse hits from 1 to 92 per 100. Random hits remained zero. |
| P2 18 | Cache | Scan 1.18 → 2.29, cleanup 2.45 → 3.71. Four unused variants removed. Five live variants, edits and saved notes preserved. |
| P2 19 | Templates | 59 → 62. Named template survived reload and rendered expected fields. |
| P2 20 | Personal references | 1965 → 254, versus 2,453 ms on the preceding build. Four cached reads, two references. Cached requests now overlap, and plain-text grading no longer imports image and equation libraries. Formula-heavy workloads can still pay those costs. |

## Package and verification

| All emitted chunks | Original | Previous | Current | Current gzip |
| --- | ---: | ---: | ---: | ---: |
| JS, kB | 1,174.06 | 1,227.29 | 1,172.21 | 385.81 |
| CSS, kB | 64.37 | 69.94 | 64.32 | 18.21 |

[Original build](../2026-12-17-all-local/build-before.txt), [current build](build.txt), and [verified asset bytes](assets.json). Totals include lazy chunks. The separate PDF worker remains 1,271.92 kB, 379.44 kB compressed. The build omits unused PDF viewer exports, uses shorter scoped CSS selectors and stores repeated KaTeX glyph dimensions once. [All 2,038 glyphs across 18 fonts](metrics.json) matched the installed library exactly. All 20 JS, worker and CSS assets matched the running release under plain and gzip requests.

Run `sh benchmark/local.sh` from the checkout with the archived studies and local benchmark dependencies installed. The new quality gate runs after browser detection. The three release timing tests use `cargo test --release --offline --lib -- --ignored --nocapture --test-threads=1`. The grader tests use `cd benchmark && .venv/bin/python -m unittest test_evaluate test_published`. The smoke test ran the existing `web/e2e/smoke.spec.ts` in Chrome with a temporary Playwright configuration and ASTER_BIN pointing at the release executable. Additional checks used `benchmark/.venv/bin/python benchmark/save_latency.py` on macOS, [three release timing tests](timing-tests.txt), [seven grader tests](graders.txt) and a [Chrome smoke test](smoke.txt). The regular suite passed 214 Rust, 9 proxy, 36 Python and 109 web tests. Svelte reported no diagnostics. One dependency deprecation warning remains. The tests used temporary homes and no paid inference.
