# Aster regression retest · 17 December 2026

The baseline is the preserved release from immediately before the four optimizations, after Auto was removed. Both binaries use the same live Chandra deployment, with zero minimum workers, a four-worker limit and a 120-second idle setting. Holding the service constant isolates client changes. The [previous study](../2026-12-17-four/README.md) includes the earlier 30-second deployment.

## Site

Find can load saved readings without blocking Convert. Changing tabs or closing tools invalidates an outstanding response. The temporary PDF preview, single-model conversions and background queue remain in place.

[Original Chrome runs](web-original.jsonl) and [updated Chrome runs](web-updated.jsonl) alternated in two blocks of four with opposite order. Each used an isolated Aster home, empty cache, fake OCR and identical four-page PDFs. Values are medians of four launches in milliseconds. The machine was under heavy load, so timings include both the Chrome automation measurement and the DOM update after click dispatch.

| Measurement | Original | Updated |
|---|---:|---:|
| Open preset through Chrome | 105 | 71 |
| Click dispatched to preset DOM ready | 5.65 | 5.75 |
| Return to reader after starting | Manual after completion | 85 |
| Click dispatched to temporary preview DOM ready | Unavailable | 22.7 |
| Preview visible to Chrome automation | Unavailable | 109.5 |
| All four readings | 1,841 | 1,724 |

With a one-second artificial delay on the request for saved readings, the [original](slow-original.json) took 1,415 ms and the [updated reader](slow-updated.json) took 76 ms to open Convert. This is one stress trial. Normal preset rendering cost was essentially unchanged. The new dialog no longer waits for Find. The original completion metric waits for a dialog message. The new metric polls the page endpoint at 20 ms intervals. One updated launch took 850 ms to dismiss and 854 ms to observe the preview even though the page itself produced the preview in 19 ms. All samples were retained.

Chrome verified that a [job continued after closing the tab](closed.json). The [Fast workflow](fast.json) exercised compare, region, find, review and export. The [other reader workflows](remaining.json) covered the page map, retries, restore, local text extraction and chapter export. All 109 frontend tests and 216 active Rust tests passed. Three Rust tests were ignored. Svelte checks and Clippy passed.

## Live OCR

Each [trial](../../../benchmark/four.py) uses 16 generated pages in a fresh server process with prewarming off. First passage means 96 characters after stripping HTML from the stream, not the PDF preview. First page measures the finished visible page. Total includes completion and caching of all pages. Output verification compares Markdown hashes against the original fixture and checks for empty or truncated pages.

### Timing choice

Chandra previously held most pages for 96 streamed characters or a four-second deadline. In both candidates the visible page goes first, three more uploads can start 300 ms later, and the rest start on the first token or a time limit, whichever comes first. A shared four-second fallback remains if the first upload stalls.

The [650 ms candidate](crossover.jsonl) averaged 23.698 s versus 23.825 s for the original in its warm comparison. Its first passage averaged 5.082 s versus 4.871 s. After the pause its first passage was 5.542 s versus 5.323 s. I chose the 1,250 ms limit to reduce competition for the first page.

The [final comparison](second.jsonl) ran updated, original, original, updated in that order on the same warm deployment. The following are two-run means in seconds. Small differences may be noise.

| Warm measurement | Original | Updated | Difference |
|---|---:|---:|---:|
| First stream | 1.324 | 1.333 | 0.010 later |
| First passage | 4.944 | 5.011 | 0.067 later |
| Visible page done | 21.702 | 21.693 | 0.009 earlier |
| All 16 pages | 23.924 | 23.607 | 0.317 earlier |

Both original totals exceeded both updated totals in this test. The difference is small and does not imply a large-book speedup. The time to the first readable passage increased slightly even though the first page finished at essentially the same time.

### Final Chrome verification

I repeated the four-launch comparison after adjusting the upload limit. [Original](final-original.jsonl) and [updated](final-updated.jsonl) medians in ms are below. The [closed-tab test](final-closed.json) also passed again. The final server returned the built index with Chandra selected and connected.

| Measurement | Original | Updated |
|---|---:|---:|
| Open preset through Chrome | 67 | 51 |
| Preset DOM after click | 2.95 | 3.55 |
| Dismiss dialog | Manual | 52 |
| Preview visible to Chrome automation | Unavailable | 58 |
| Preview DOM after click | Unavailable | 21.25 |
| All four readings | 1,824.5 | 1,644.5 |

### Startup and repeats

The fresh original cold attempt spent over five minutes bringing up the worker. The harness stopped on its 300-second limit, after compilation, before a completed page. No cold speedup is inferred from that failure. The test harness now permits the same 900-second wait as the client. The [resumed run](original.jsonl) took 35.377 seconds on the newly initialized worker. It is excluded from the matched warm comparison. All completed repeat trials use a new client after a 60-second pause and a check of the active worker count.

| After a 60-second pause | Original | Updated | Difference |
|---|---:|---:|---:|
| First stream | 1.757 | 1.294 | 0.463 earlier |
| First passage | 5.323 | 4.939 | 0.384 earlier |
| Visible page done | 22.098 | 21.637 | 0.461 earlier |
| All 16 pages | 24.427 | 23.391 | 1.036 earlier |

Both reported one active worker after the pause. Each result is one observation. Neither the speedup nor the previous slowdown proves that a specific idle setting improves speed.

### Completed cold checks

After the deployment returned to zero active workers, the [updated binary](cold.jsonl) ran first, followed by another return to zero and a fresh [original binary](cold-original.jsonl) run. The earlier timed-out original run is not counted as a completed trial.

| Cold measurement in seconds | Original | Updated |
|---|---:|---:|
| First stream | 20.061 | 14.846 |
| First passage | 35.732 | 28.332 |
| First page | 52.503 | 44.816 |
| All 16 pages | 54.265 | 45.289 |

Cold startup depends on worker availability, snapshot restoration and compilation. This is one completed run per binary, so the 8.976-second difference cannot be attributed to the client change alone. Modal logged distributed worker connection warnings around the cold runs. Both completed successfully.

All 224 page hashes across 14 completed live runs matched the same 16 original pages. These are repeated checks of output consistency on synthetic prose, not a new accuracy evaluation. The Chandra daily meter moved from [0.2569 USD](meter-before.txt) to [0.6615 USD](meter-end.txt), a difference of about 0.405 USD. This app-level reading can include delayed charges and excludes any subsequent idle billing.
