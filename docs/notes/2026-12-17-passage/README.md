# Time to readable OCR · 17 December 2026

The baseline is the saved Aster release before the four reader optimizations, after Auto removal. Both clients use the same deployed Chandra endpoint with a 120-second idle window and at most four workers. No deployment changes were made in this round.

## When a person is waiting for OCR

If the reader has no suitable PDF preview, the visible page starts first. Up to three followers may upload on the first chunk or after 650 ms. Remaining uploads wait for 80 non-whitespace characters outside layout tags, first page completion, or a shared four-second fallback. The reader sends opening chunks immediately for the first 512 bytes and draws them on animation frames. Later updates use normal batching. The evaluation metric remains the original 96 characters after removing HTML and trimming outer whitespace. The scheduling threshold and benchmark metric are independent.

If the reader displays a preview, changes pages or loses its last subscriber, Aster releases the other uploads. An unattended job skips the hold. A preview remains temporary and cannot enter saved notes or the OCR cache.

### Live warm comparison

The [benchmark](../../../benchmark/four.py) used identical 16-page synthetic PDFs, a fresh client and empty local cache for each pass. Times in seconds start at submission. A passage is measured at the event stream, before Chrome paints. Each warm value is a two-run mean. Trial order was updated, original, original, updated. The execution session stopped during the last run. The [first three completed runs](crossover.jsonl) were retained and the [missing updated run](resume.jsonl) was repeated while the deployment was still warm. The service health check took 614 and 721 ms for the updated runs and 520 and 546 ms for the originals.

| No preview | Original | Updated | Difference |
|---|---:|---:|---:|
| Stream begins | 1.263 | 1.388 | 0.126 later |
| First readable passage | 4.792 | 4.053 | 0.739 earlier |
| Visible page complete | 21.574 | 21.205 | 0.369 earlier |
| All 16 pages complete | 23.801 | 26.228 | 2.428 later |

The first chunk can consist of layout markup. The text arrived earlier in both updated runs, but holding the bulk uploads costs about 10% in full-document throughput on this fixture. This comparison does not establish the same percentage on books, handwriting or tables.

### When a preview is available

In a [separate live simulation](preview.jsonl), the client reported a preview 25 ms after submission. All 16 pages finished in 23.287 s. The first OCR passage arrived in 6.840 s and the first page finished in 23.247 s. The preview provides the initial readable text in this path. This was one trial. [Chrome](final/preview-signal.json) separately verified the real reader emitted the signal and received a successful response. Preview timings below come from Chrome, not from the simulated signal.

## Local reader

Four launches of each embedded build in Chrome using fresh libraries and a local fake model. The [original](final/web-original.jsonl) and [updated](final/web-updated.jsonl) builds were interleaved. Medians are in milliseconds.

| Action | Original | Updated |
|---|---:|---:|
| Open conversion preset in Chrome | 84 | 50.5 |
| Preset DOM ready after click dispatch | 3.00 | 3.35 |
| Return to reader | Manual after completion | 48.5 |
| Preview visible in Chrome | Unavailable | 51.5 |
| Preview DOM ready after click dispatch | Unavailable | 21.4 |
| Four completed readings | 1,818.5 | 1,630 |

The original completion check waited for a dialog message. The updated check polled for all pages every 20 ms. With a one-second simulated delay on Find, opening Convert took [1,367 ms originally](final/slow-original.json) and [81 ms after the change](final/slow-updated.json). These are single stress trials. Browser automation includes scheduling overhead.

[Closing the tab](final/closed.json) left the background job running to completion. [Fast and review tools](final/fast.json) and [history, extraction and export](final/remaining.json) passed. All 219 active Rust tests and 109 frontend tests passed, with three ignored Rust tests. Clippy, formatting, Ruff and Svelte checks passed. The running server returned the rebuilt index with Chandra selected and connected.

## Other trials

A [precheck](precheck.jsonl) reproduced the prior slowdown, 5.687 s versus 5.182 s for the original. A [timing-only candidate](pairs.jsonl) was inconsistent. One original run took 92.892 s to finish after reaching the first passage at 5.202 s. That whole exploratory block is separate from the final comparison. Its repeat used the subsequent text-aware candidate. The [text-aware candidate](prose.jsonl) averaged 3.977 s to the first passage versus 4.817 s originally. It had the same full-job tradeoff. The final build adds release on preview, page change and viewer disconnect.

## One-minute repeat and cold starts

After the 60-second pause both runs reported one active worker. These are individual observations. The [original repeat](prose.jsonl) ran after the reverse-order block and the [final repeat](resume.jsonl) after the resumed warm comparison.

| Warm repeat in seconds | Original | Updated |
|---|---:|---:|
| Stream begins | 1.318 | 1.283 |
| First readable passage | 4.834 | 3.963 |
| Visible page complete | 21.623 | 21.204 |
| All 16 pages complete | 24.032 | 26.101 |

Each cold trial began after scale-down. The [original](cold-aster-before-four.jsonl) and [updated](cold-aster.jsonl) clients each completed one pass without retries.

| Cold start in seconds | Original | Updated |
|---|---:|---:|
| Health check | 7.817 | 9.936 |
| Stream begins | 9.782 | 11.588 |
| First readable passage | 23.617 | 25.728 |
| Visible page complete | 40.327 | 42.443 |
| All 16 pages complete | 42.771 | 44.337 |

The updated cold passage arrived 2.111 s later. The health check alone took 2.119 s longer. One trial per build cannot separate startup variability from a change in client performance.

## Output and cost

All 320 page hashes from 20 completed runs, including exploratory builds, matched the [original outputs](../2026-12-17-four/original.jsonl). These are repeated reads of 16 synthetic pages and establish output consistency on that fixture only.

The app's daily Modal meter increased by $0.397 between the [starting](before.txt) and [ending](after.txt) readings. One worker was still active at the end. This snapshot excludes subsequent idle charges and may include other activity.
