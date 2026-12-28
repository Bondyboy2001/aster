# Aster conversion benchmarks · 17 December 2026

The baseline is the saved release immediately before these four changes, after Auto was removed. The prior 500-page book used different content and is excluded from the timing comparison.

## Chrome and local server

Four launches per build with a fresh profile, empty temporary library, four-page mixed PDF and isolated fake OCR endpoint. The [original](web-old.jsonl) and [final](web-final.jsonl) measurements are medians in milliseconds. The original reader kept the dialog open until it finished. The new reader releases the dialog after the server accepts the job. Preview time includes dismissal.

| Measurement | Original | Updated |
|---|---:|---:|
| Open Convert preset | 111 | 167 |
| Return to reader after starting | Manual close after completion | 146 |
| Temporary preview in Markdown pane | Unavailable | 182 |
| Four completed readings | 1,850 | 1,780 |

The original completion measurement waits for the dialog message. The new test polls the pages endpoint every 20 ms. Preview timing uses a Chrome locator after clicking Convert. The separate groups of runs had variable host load. The 56 ms preset slowdown and 70 ms completion gain are observations, not reliable predictions of live OCR speed.

The [tab-close test](main-closed.json) verified that Chandra finished all four pages after Chrome closed the tab. A [separate test](closed.json) covered a model override. The [Fast workflow](fast-final.json) also covered compare, crop, search, review, and export. The preview is plain text, never saved. It skips scans without embedded text and rejects code, tables and unsuitable prose. OCR replaces it automatically. Stop remains available in the reader. Finish or stop a preset job before switching the library model.

## Live Chandra on Modal

[Benchmark script](../../../benchmark/four.py) generated the same 16 synthetic pages for every pass. No personal documents were uploaded. Each pass used a separate Aster process and an empty cache, prewarming disabled. Each row is one trial, in seconds. Time starts at Run. The stream can start with markup. Visible page means page one fully processed and cached.

| Test | First stream | Visible page | All 16 |
|---|---:|---:|---:|
| [Original](original.jsonl) cold | 136.660 | 167.410 | 169.596 |
| [Updated](new.jsonl) cold | 112.591 | 143.360 | 145.494 |
| Original immediate | 1.966 | 21.903 | 24.624 |
| Updated immediate | 1.463 | 21.457 | 24.697 |
| Original after 60 s | 1.631 | 21.618 | 24.454 |
| Updated after 60 s | 2.171 | 22.098 | 25.409 |

Cold health checks took 134.6 and 110.4 seconds. This accounts for essentially all the cold difference. Both deployments still reported one active worker after the pause. The 120-second window showed no benefit at this gap. The repeat job was 0.955 s slower. The updated cold and repeat trials used the initial staged uploader before final queue safeguards. The paired test below uses the final binary.

### Same warm deployment

The [paired trial](pair.jsonl) ran the original binary then the final binary on the updated deployment. After the visible page starts streaming, three followers can upload. The rest wait until 96 raw characters arrive, the page finishes or a shared four-second fallback expires. The passage metric separately counts 96 characters after stripping HTML from the first page’s stream.

| Measurement | Original | Updated | Change |
|---|---:|---:|---:|
| First passage | 4.869 s | 4.595 s | 0.274 s earlier |
| Visible page complete | 21.677 s | 21.619 s | 0.058 s earlier |
| All pages | 24.532 s | 24.971 s | 0.439 s slower |

The same 16 Markdown hashes matched across all eight trials, with 128 nonempty, untruncated readings. This measures consistency on this fixture. It does not establish accuracy on other documents. The staged uploader showed a modest early gain and a small throughput penalty. One pair cannot establish a repeatable speedup.

### Deployment and cost

Modal reported a 120-second scaledown window, maximum four workers and no minimum or buffer configured. The extra 90 seconds adds about $0.028 per worker for a fully used idle extension at Aster’s estimated rate. The app’s daily Modal meter advanced from $0 to $0.203 by 15:20:44 UTC while benchmarking was still in progress. This excludes later usage and final idle time. It is not an invoice.

Validation passed with 216 Rust tests, three ignored, 109 frontend tests, Svelte checks, Clippy, and the Chrome workflows. The rebuilt local server returned the built index and reported Chandra selected.
