# First upload and full-document timing · 17 December 2026

The [original binary](binaries.txt) is the saved release after Auto removal and before the four reader changes. Both builds use the same deployed Chandra service with a 120-second idle window. No model, GPU, billing setting or deployment changed during the comparison.

The initial Chandra request to an HTTPS Modal endpoint now uploads while a shared health check runs. That check remains independent of page cancellation. Retries and followers still wait for readiness. Once ready, followers can upload on the first token or 600 ms after the first upload starts. They previously waited up to four seconds for readable text. A four-second safety timeout remains if the first page never reaches upload. Preview, navigation and viewer disconnect can still release the queue earlier.

## Chrome and local server

Medians of four alternating [original](final/web-original.jsonl) and [updated](final/web-updated.jsonl) Chrome launches with isolated libraries and a local fake model. These use the same release binaries as the live comparison.

| Measurement in milliseconds | Original | Updated |
|---|---:|---:|
| Open Convert | 97.5 | 72 |
| Preset DOM ready from click dispatch | 3.85 | 3.60 |
| Return to reader | Manual after completion | 133 |
| Temporary preview visible | Unavailable | 136.5 |
| Preview DOM ready | Unavailable | 38.85 |
| Four pages complete | 1,849 | 1,656.5 |
| Open Convert with delayed Find, one trial | [1,069](final/slow-original.json) | [67](final/slow-updated.json) |

The original completion check waits for the dialog message. The updated check polls the pages endpoint every 20 ms. The [preview signal](final/preview-signal.json), [background completion on close](final/closed.json), [review tools](final/fast.json), [history, extraction and export](final/remaining.json) passed. The [earlier browser run](web-updated.jsonl) before extracting the eligibility check showed a 64.5 ms median preview. Chrome launch timings varied across the two sets of tests.

The full check script passed 219 Rust, 9 proxy, 36 Python and 109 frontend tests. Three Rust tests were ignored. The Python suite emitted a Starlette test client deprecation warning. Formatting, Clippy and Svelte checks passed.

## Live Modal runs

[Benchmark script](../../../benchmark/four.py) with a fresh server, empty cache and the same synthetic 16-page PDF in every run. Import prewarming was disabled. Time starts at submission and ends at the event stream, before Chrome paint. Passage means 96 characters after stripping layout tags and trimming whitespace. The stream may start with markup.

### Paired warm runs without a preview

Means of [original then updated](pair.jsonl) and [updated then original](reverse.jsonl). A separate preview trial ran between pairs. Warm health checks took 527–547 ms. Timing deltas use unrounded means.

| Seconds | Original | Updated | Change |
|---|---:|---:|---:|
| Stream begins | 1.283 | 1.118 | −0.165 |
| First readable passage | 4.546 | 4.665 | +0.120 |
| Visible page complete | 21.317 | 21.367 | +0.050 |
| All 16 pages complete | 23.954 | 23.313 | −0.642 |

Both full jobs beat the original. Both first passages arrived later, by 79 and 160 ms. The [previous version](../2026-12-17-passage/README.md) averaged 4.053 s to readable text and 26.228 s to completion in a different session. The new schedule gives up part of that reading head start.

In a [separate preview trial](preview.jsonl), the updated client signalled available PDF text after 25 ms. OCR text arrived at 4.709 s, the visible page finished at 21.373 s and the job finished at 23.218 s. This simulates the signal. The Chrome tests above time the real preview.

A [discarded experiment](stagger.jsonl) split followers into two groups at 300 and 1,100 ms. The first passage took 4.839 s versus 5.034 s in its paired original and completion took 23.804 s versus 24.488 s. The extra scheduling logic gave no clear advantage in absolute times. This trial is excluded from the final build means.

### Immediate and one-minute repeats

The [original](original.jsonl) and [updated](updated.jsonl) runs each followed that build's own cold start on separate workers. Both reported one active worker after 60 seconds. Worker speed can differ across starts, so the same-worker pairs above better isolate the scheduling change.

| Seconds | Original immediate | Updated immediate | Original after 60 s | Updated after 60 s |
|---|---:|---:|---:|---:|
| Stream begins | 1.313 | 1.316 | 1.403 | 1.413 |
| First readable passage | 4.619 | 4.570 | 4.614 | 4.504 |
| Visible page complete | 21.275 | 19.022 | 21.367 | 19.026 |
| All 16 pages complete | 24.067 | 20.614 | 24.015 | 21.017 |

Across all four no-preview warm trials per build, the stream began in 1.320 versus 1.241 s, readable text arrived in 4.581 versus 4.601 s, the visible page finished in 21.319 versus 20.195 s and the document finished in 23.998 versus 22.064 s. Completion improved in every comparison. The first passage moved in both directions, with a mean delay of 20 ms.

### Cold starts

Each run waited until Modal reported zero active workers. The first pair ran [original](original.jsonl) then [updated](updated.jsonl). The reverse pair ran [updated](cold-aster.jsonl) then [original](cold-aster-before-four.jsonl) after restarting an interrupted wait for scale-down. These are means of two starts per build.

| Seconds | Original | Updated |
|---|---:|---:|
| Health check | 6.822 | 6.888 |
| Stream begins | 8.643 | 8.855 |
| First readable passage | 22.711 | 22.480 |
| Visible page complete | 39.418 | 37.917 |
| All 16 pages complete | 41.499 | 38.394 |

The first readable passage arrived 0.746 s later in the first pair and 1.209 s earlier in the second. The mean improved by 0.232 s. These samples cannot establish a reliable cold-start speedup. The first raw chunk arrived 0.213 s later on average. Full completion improved by over three seconds in both pairs.

### Output and cost

Across 15 completed runs including the separate experiment, 240 of 240 page hashes matched the [original fixture](../2026-12-17-four/original.jsonl). All outputs were nonempty and untruncated, with zero recorded retries. Repeating the same 16 synthetic pages tests consistency only. The daily Modal meter rose by $0.360 between the [initial](before.txt) and [final](end.txt) checks. It may include unrelated activity and excludes later idle charges.
