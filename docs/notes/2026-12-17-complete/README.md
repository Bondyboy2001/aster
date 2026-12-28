# Aster · local comparison with the original baseline

17 December 2026 · macOS arm64 · release server with embedded UI · Google Chrome

## Findings

**Recognition improved on both archived studies.** Auto scored 99.27 on the controlled set and 94.59 on the published set. It restored the original table and derivation scores. Check found 15 more known problem reads, with 816 still missed.

**Navigation improved, but save latency remains unresolved.** The original-protocol random jump medians improved at all three sizes and adjacent turns fell from 28 ms to 7.5–9 ms. The 500-page opening median remained 4.5 ms slower. The 100-page incremental heap grew by 1.7 kB, within the original range. The 500- and 1,000-page deltas fell by 44.2 and 56.6 kB. Chapter and full saves were slower at all sizes during disk pressure.

**After free space recovered to over 9 GiB**, [three further trials per size](recovered.jsonl) put opening, navigation and whole-book saves at or below their original medians. The following results are separate from the six trials above. The 10-page save remained 1–6 ms slower and the 100-page heap was 852 bytes higher. The data do not isolate code effects from machine load. The export still waits for durable storage.

| Pages | Open | Random jump | Next page | Save 11–20 | Save all | Heap MB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 137 → 100 | 33 → 29 | 28 → 6 | 10 → 11 | 9 → 9 | 0.955 → 0.956 |
| 500 | 95 → 91 | 32 → 27 | 28 → 6 | 9 → 12 | 22 → 16 | 1.404 → 1.349 |
| 1,000 | 115 → 91 | 31 → 30 | 28 → 6 | 9 → 15 | 43 → 29 | 1.875 → 1.831 |

**Workflow timings to watch.** Against their first measurements, four-page Auto classification rose 90 → 107 ms and personal reference scoring rose 1,965 → 2,453 ms. Batch completion rose 1,630 → 1,732 ms with simulated replies. Smaller changes and full ranges appear in [workflow measurements](workflows.csv). None of these features had an original pre-P0 measurement.

## Reader performance

Three [original trials](../2026-12-16-reader.jsonl) per size versus six final trials in [batch one](original-protocol.jsonl) and [batch two](original-repeat.jsonl). Values show original → final medians in ms except JS heap in decimal MB. The original executable was unavailable. The machine was under load and ran out of free space while seeding one later extended trial. That failed setup produced no timing. The replacement trial completed. These are historical comparisons across sessions, so a change in timing cannot by itself identify its cause.

| Pages | Open | Random jump | Next page | Save 11–20 | Save all | Heap MB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 137 → 96.5 | 33 → 30 | 28 → 9 | 10 → 17.5 | 9 → 17 | 0.955 → 0.957 |
| 500 | 95 → 99.5 | 32 → 29.5 | 28 → 7.5 | 9 → 22.5 | 22 → 35 | 1.404 → 1.359 |
| 1,000 | 115 → 99 | 31 → 29.5 | 28 → 9 | 9 → 14.5 | 43 → 55 | 1.875 → 1.818 |

Each trial opens a fully cached synthetic book, visits the last page, midpoint and page 10, advances to page 15, then writes two notes. Playwright waits for the expected Markdown heading. Timings pool moves by type. All headings in the saved files were checked in order. The page and index responses contained 11,871, 13,471 and 15,474 decoded bytes, unchanged at every size. Heap is the change in retained main-thread JavaScript after garbage collection, excluding the PDF worker and native memory. The starter PDF is unread, so it now loads document tools before the first heap sample. This comparison measures the incremental cost of opening a cached book and cannot establish lower total browser memory.

[Ranges and batch medians](comparison.csv) include a separate [extended protocol](reader.jsonl) with 12 additional jumps. Across 135 nonadjacent moves, Enter to the matching DOM heading took 2.70 ms median and 12.20 ms p95. The DOM measurement excludes locator polling, PDF completion and screen refresh. It has no original baseline. [Navigation by size](navigation.txt)

Changes include early loading of the selected page, shared metadata for distant pages, reuse of verified cache entries during export and skipping duplicate parsing of non-mathematical text. The exporter still flushes the new note to disk before reporting success. The [intermediate build](before-preview.csv) shows the result before moving page loading to mouse-down and avoiding an extra index conversion. A separate [high-load run](under-load.csv) overlapped other work and included a 1,600 ms full save. Neither batch is pooled into the final result.

In a [separate disk check](save-latency.jsonl), 36 ten-page exports with new filenames took 22.54 ms median, ranging from 8.98 to 101.63 ms. Interleaved 40 kB file writes with a full disk flush took 8.51 ms median, ranging from 4.53 to 68.67 ms. Storage latency varied substantially. The file writes are a control, so their median cannot be subtracted to infer application overhead. The app still needs to check the cache, assemble the note and update the save record.

**Distribution size.** The [original build log](../2026-12-17-all-local/build-before.txt) lists 1,174.06 kB of JS and 64.37 kB of CSS. [Final assets](assets.json) total 1,227.29 kB of JS and 69.94 kB of CSS before compression, still up 4.5% and 8.7%. The release serves 394.57 kB and 18.47 kB respectively with gzip, plus a separate 379.44 kB PDF worker. These totals include lazy chunks. The 10,006,016-byte binary was verified by fetching all 19 assets with gzip and plain responses and comparing decoded bytes to the build. An equivalent compressed original was unavailable.

## Recognition and routing

The [original rules](original-rules.csv) reproduced the [original 450 strategy rows](../2026-12-16-replay.csv) byte for byte. The studies have 5,022 scheduled attempts, including three missing OXR results, across nine engines and three trials. GLM-OCR and Nanonets lack archived results. Scores out of 100 use the original graders. The controlled 150-page set and published 36-page set have different scoring criteria. The latter covers just two works. These examples guided the heuristics, so this is an in-sample check.

| Policy | Controlled | Published | Estimated USD for 150 / 36 pages |
| --- | ---: | ---: | ---: |
| Original default, LightOnOCR | 81.52 | 77.87 | — |
| Original Surya → Chandra font rule | 98.50 | 94.20 | — |
| Previous two-engine Auto | 98.77 | 94.20 | — |
| **Current Auto** | **99.27** | **94.59** | 0.214 / 0.198 |
| Quality, Chandra | 98.66 | 94.24 | 0.146 / 0.082 |
| Fast, Surya | 98.28 | 89.77 | 0.060 / 0.048 |
| Economy with all engines connected, Indra | 63.14 | 67.57 | 0.009 / 0.005 |
| Surya followed by selective Chandra retries | 98.84 | 90.32 | Depends on cache |
| Local text where offered, then Auto | 99.27 | 94.60 | Depends on selection |

[Current policies](gaps.json) use the model selected for every page. The [two-engine replay](replay.csv) retains the earlier reader-auto label solely for comparison. [Estimated session prices](presets.jsonl) assume no learned pace or cache hits and include startup and idle time. Auto has the best score among these presets but pays startup for three engines. The original experimental Unlimited → Chandra font rule scored 94.69 on published pages, 0.10 above current Auto, and 95.27 on controlled pages.

## All 20 priorities

For workflows absent in the original app, the tables use the first [reader tools](../2026-12-17-tools.md) and [library](../2026-12-17-p2.md) medians when available. A single value is a new measurement. All workflow times below are ms, three trials per workflow, including browser or loopback overhead. See [ranges](workflows.csv), [reader trials](tools.jsonl), [new features](remaining.jsonl) and [library trials](library.jsonl).

### P0

| Rank | Feature | Evidence |
| --- | --- | --- |
| 1 | Presets and routing | All four presets selectable. Classification 90 → 107, conversion 1846 → 1833. The previous [lazy tool load](before-preload.jsonl) took 159 ms for classification. Auto used Chandra / LightOn / Surya on 55 / 55 / 40 controlled pages and 32 / 1 / 3 published pages. [Tables and derivations](categories.csv) both returned to 100 from 96.88 and 97.77. |
| 2 | Continuous checks and review filter | The live badge appeared on a malformed cached page. Review-only hid unread pages. [Checks](review.jsonl) flagged 2,045 of 2,861 evaluator-flagged reads, up from 2,030. No other controlled reads were flagged. The 816 misses include 270 OCRia and 170 Unlimited. A page-level match can flag a different issue. No equivalent published labels exist. |
| 3 | Compare and accept | 218 → 211. The chosen reading survived reload separately from the base result. |
| 4 | Join code and prose | [Python syntax trees](joins.csv) matched on 3 → 9 Chandra, 0 → 9 Surya and 0 → 6 OXR examples out of nine each. Six other engines produced no candidates. Tests covered adjacent prose, hyphenation across three pages, explicit opt-in and invalid breaks. General prose quality remains unmeasured. |
| 5 | Selective retry | 1851 for one simulated alternative. An edited page was skipped. Replay attempted 10/450 controlled and 24/108 published retries and accepted 10 and 6. Fewer warnings do not guarantee a better transcription. |

### P1

| Rank | Feature | Evidence |
| --- | --- | --- |
| 6 | Chapter export | 59 → 59. Two notes, order, indentation and approved join verified. |
| 7 | Document search | 29 → 30. A unique term located page four. |
| 8 | ETA and cost | [One historical 500-page pair](pace.json) reduced absolute ETA error from 60.73 s to 2.46 s. Estimated active spend fell from $0.287 to $0.209. Billing accuracy remains unmeasured. |
| 9 | Region OCR | 220 → 216. Reading a crop left the full reading intact. |
| 10 | Quality map | Four-page check 62 → 54. Three-page map 130. Two flagged and one unread page verified. |
| 11 | PDF text shortcut | 54 for one prose page with no OCR requests. Raw text scored 28.92 / 49.95. Rejecting pages with diagram captions removed 15 unsafe suggestions. Final coverage was 0/150 and 1/36, so savings on these documents are minimal. Preview before use. |
| 12 | History | Restore 68. Prior Markdown and extracted text survived restart. Figures are outside version history. |
| 13 | Cleanup | Combined export 59. All three repeated headers and footers disappeared with cleanup enabled. Default export and stored text stayed intact. |
| 14 | Configurable warmup | Library switch persisted after restart. Two imports triggered one local health request per selected engine [enabled](prewarm-1.txt) and zero [disabled](prewarm-0.txt). |
| 15 | Source links | Same export as #13. Three correct page anchors versus zero by default. Links include the local PDF path and require a reader that supports file links. |

### P2

Library timings come from a repeat after disk space recovered. During a [concurrent build](library-under-load.jsonl), queueing took 12.03 ms and scoring took 2,260 ms. On the [earlier build](library-before-preview.jsonl), those medians were 0.72 ms and 853 ms respectively. The library implementation was the same in all three runs.

| Rank | Feature | Evidence |
| --- | --- | --- |
| 16 | Scheduling | Queue 1.04 → 2.52, finish eight simulated pages 1630 → 1732. Restart, engine gating, cancellation and empty resubmission verified. |
| 17 | Adaptive prefetch | Page 18 fetched by page 15 in all nine extended trials. [Simulation](prefetch.jsonl) gave 0 → 95 forward hits and 1 → 92 reversal hits per 100. Peak retained window grew from three to five. Scattered jumps remained at zero hits and 300 requests. |
| 18 | Cache management | Scan 1.18 → 1.05, cleanup 2.45 → 3.0. Four orphan variants removed and five live ones preserved, including edits and a saved note. Small fixture. |
| 19 | Custom templates | 59 → 61. Template persisted and rendered the expected fields and content. |
| 20 | Personal references | 1965 → 2453. Four cached readings on two references, with manual edits excluded. Includes grader startup. |

## Reproduction

Run `sh benchmark/local.sh` from the repository root with the archived studies, Chrome, release dependencies and benchmark virtual environment installed. This writes to a fresh temporary directory. Tests use disposable homes and fake endpoints. No live OCR was run. The extra macOS file comparison uses `ASTER_TEST_EMBEDDED=1 benchmark/.venv/bin/python benchmark/save_latency.py`. The [release timing tests](timing-tests.txt) run separately with `cargo test --release --offline --lib -- --ignored --nocapture --test-threads=1`. The regular checks passed 214 Rust, 9 proxy, 36 Python and 105 web tests. Svelte reported no diagnostics. Python emitted a dependency deprecation warning.
