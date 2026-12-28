# Chandra on a 500-page book · 13 December 2026

The [book benchmark](../../benchmark/book.py) ran the release client against the deployed Chandra endpoint with zero running workers and an empty local cache at the start of each trial. Both runs used the same PDF (BLAKE3 prefix 311dd1b91f071f67). It contains the 150 reference pages from Aster’s controlled study plus 350 labelled variants. Only the first 150 have reference answers. The variants count towards time, cost and the comparison of Markdown across runs.

The client change lets 16 uploads start immediately and adds one every 80 ms until the queue is full. Both clients allow 128 in-flight requests. The server configuration stayed the same, with up to four A10Gs, 32 sequences each, a 30-second idle window and no minimum worker count. No changes to model, precision, prompts, resolution or token limits.

## Results

| Client | First result | 100 pages | 250 pages | 500 pages | Retries | Score /100 |
|---|---:|---:|---:|---:|---:|---:|
| Original | 60.3 s | 149.3 s | 226.8 s | 342.3 s | 0 | 98.66 |
| Paced | 35.0 s | 97.6 s | 159.9 s | 233.0 s | 63 | 98.66 |

The paced trial took 109.3 seconds less (31.9%). Worker availability differed substantially. Modal showed workers starting about 7, 74, 86 and 144 seconds after baseline launch, compared with 8, 17, 19 and 26 seconds with pacing. The original trial included a new snapshot build. All four workers restored from snapshots in the paced trial. This is one trial each, and the timing difference cannot be attributed solely to pacing.

From 100 to 500 completed pages, when all four workers were up in both trials, the elapsed times were 193.1 and 135.4 seconds. That interval includes work started earlier. The paced run saw 31 and 32 HTTP 408 responses on two workers at startup. The client recovered all of them. There is no evidence here of fewer retries.

No pages failed or were truncated. Reference scores were 98.6613 and 98.6596 out of 100. Only pages 276, 410, 439 and 486 differed beyond whitespace. After normalizing HTML and Markdown table formatting and LaTeX alignment, their content matched. All four are labelled variants outside the scored 150 pages.

Modal’s app-level meter before credits moved from $4.59024605 to $4.98729925 to $5.32981588. The two sessions cost approximately $0.397 and $0.343 including shutdown, a 13.7% difference. Meter updates can lag. Modal showed zero workers after both runs.

To compare saved runs, use `benchmark/.venv/bin/python benchmark/book.py compare baseline paced`. To run a new paid trial, build the release binary and use `benchmark/.venv/bin/python benchmark/book.py LABEL` with a fresh label.

## Limiting uploads waiting for response headers

The 63 retries in the paced trial matched 63 HTTP 408 responses at 20:12:21 UTC from two workers (31 and 32). At 20:12:16 their vLLM logs showed only three and four running requests. The local Modal SDK's ASGI wrapper emits a 408 when its first request message is missing or late. The Aster proxy reports its own upstream transport errors as 502. Together these point to a failure delivering inputs during startup. The original logs did not capture error bodies, so they cannot prove which component timed out.

Pacing alone allowed up to 128 requests to accumulate while workers were starting. The [client](../../src/ocr/client.rs) now shares 16 upload permits across Chandra requests. It releases each permit at response headers, including for a streaming response. The timeout and retry policies, image encoding, model and generation settings stayed unchanged. The benchmark records 408 counts and how many responses contain Modal's missing-input message without logging page data.

| Trial | First result | 50 pages | 100 pages | 500 pages | Retries | Score /100 |
|---|---:|---:|---:|---:|---:|---:|
| Paced only | 35.0 s | 79.3 s | 97.6 s | 233.0 s | 63 | 98.66 |
| 16 awaiting headers | 48.4 s | 74.4 s | 94.8 s | 226.9 s | 0 | 98.66 |

The completed run used all four workers, each reaching 32 active sequences in vLLM logs. Modal logged exactly 500 HTTP 200 responses for page requests (136, 131, 122 and 111 per worker). All 500 pages finished without failure or truncation. The first completed page took 13.4 seconds longer. By 50 pages the run was 5.0 seconds ahead. From 100 to 500 completions it took 132.1 seconds compared with 135.4 seconds previously. The full run took 6.2 seconds less, within plausible startup variation. These results support similar book throughput. The test cannot establish a consistent speedup.

The reference scores were 98.65964 and 98.65965. Across 500 pages, six showed differences beyond whitespace. Page 154 changed heading levels. Pages 252, 253, 410, 439 and 486 matched after normalizing table and equation markup. The 150 reference pages showed no differences beyond whitespace.

A repeat with fresh workers saw its first result at 50.0 seconds, and reached 311 completions in 190.3 seconds without a retry. The Mac slept at 20:41:43 UTC and woke at 20:45:19. The workers shut down in the interim. The interrupted run was stopped and excluded from the full-book comparison.

Run `benchmark/.venv/bin/python benchmark/book.py compare paced window16` to compare the two completed trials.

## First requested page

The [benchmark](../../benchmark/book.py) now checks the page 1 API when the completion count changes. The first completed page can be a different page. The measurement is from submitting the book until Aster returns the cached output, sampled about every 0.35 seconds. Both clients start with empty caches and zero active workers.

The first experiment gave the first queued page a six-second head start. It saved time on page 1 but added 3.3 seconds to the full run. The next [runner](../../src/ocr/runner.rs) instead releases the other pages when the first page reaches the upload step. All pages can check caches and render concurrently. A cache hit, failure or cancellation releases the other pages too. If the first render stalls, the others share a one-second fallback deadline. This applies when a large Chandra job starts with no pages in flight. The 16-upload limit and 128-stream maximum remain in place.

| Run | Actual page 1 | First result | 50 pages | 250 pages | 500 pages | Retries | Score /100 |
|---|---:|---:|---:|---:|---:|---:|---:|
| Original | 83.9 s | 46.6 s | 77.1 s | 155.2 s | 227.1 s | 0 | 98.68 |
| Six-second lead | 40.6 s | 40.6 s | 77.2 s | 159.9 s | 230.4 s | 0 | 98.66 |
| Release when ready | 49.4 s | 49.4 s | 79.6 s | 158.8 s | 232.5 s | 0 | 98.66 |

The release-when-ready version removed the fixed delay. Page 1 finished 34.5 seconds earlier and its Markdown was identical to the original. Each run completed all 500 pages without retries, failures or truncation. The final run took 5.4 seconds longer end to end (2.4%). The first health check lasted 7.89 seconds versus 4.72 seconds. From 100 to 500 completions the final run took 131.8 seconds versus 133.2 seconds. This includes work started earlier. One run per configuration does not establish a repeatable wall-clock difference.

Across the 150 reference pages, the only non-whitespace Markdown change in the final trial was equivalent inverse tangent notation on page 78. Six labelled variants changed formatting and page 155 included its supplement heading. The score is a composite that also includes bounding boxes.

Compare the saved runs with `benchmark/.venv/bin/python benchmark/book.py compare windowcontrol lead leadready`.

## Earlier scaling and larger prefill batches

The [Chandra deployment](../../cloud/modal_chandra.py) now sets a [Modal concurrency target](https://modal.com/docs/guide/concurrent-inputs) of 16 inputs per worker, keeping room for bursts up to 36. vLLM still allows 32 sequences per GPU. Its scheduling budget increased from 2,048 to 8,192 tokens per step, the faster setting in the earlier [single-GPU test](2026-12-13-chandra-vllm.md). This leaves the input images, weights, precision, context, output limits, four-GPU cap and 30-second idle setting unchanged. Aster still admits at most 16 Chandra uploads waiting for response headers.

The initial deployment health check took 144 seconds to build a snapshot, outside the book timings. The first new book run also encountered snapshot creation, with an initial health check of 125.5 seconds. This startup cost is real and can recur. For the next run, Modal logged all four workers restoring from snapshots and their start times spanned the first 24 seconds. Each trial started with zero active workers.

| Version | Page 1 | 100 pages | 250 pages | 500 pages | Retries | Score /100 |
|---|---:|---:|---:|---:|---:|---:|
| Before priority | 83.9 s | 93.9 s | 155.2 s | 227.1 s | 0 | 98.68 |
| Priority, 2,048 tokens | 49.4 s | 100.7 s | 158.8 s | 232.5 s | 0 | 98.66 |
| 8,192, snapshot creation | 167.1 s | 241.7 s | 316.7 s | 386.8 s | 0 | 98.66 |
| 8,192, restore | 52.7 s | 90.4 s | 151.2 s | 223.4 s | 0 | 98.66 |
| 8,192, restore and first-token priority | 46.8 s | 88.1 s | 149.1 s | 220.3 s | 0 | 98.66 |

The shipped version lets other pages upload once the first requested page starts streaming tokens or finishes. An absolute deadline shared by all followers limits their wait to four seconds, even if the leading page stalls. Rendering and cache lookups continue in parallel. The first health check took 5.30 seconds, and all four workers restored within 21 seconds. Modal logged 128, 126, 124 and 122 successful requests across the four workers with no other page responses. No retries, failures or truncation.

The full run saved 12.2 seconds (5.3%) compared with release-when-ready at 2,048 tokens, and 6.8 seconds (3.0%) compared with the original. Most of the difference came early. The final 400 completions took 132.2 seconds versus 131.8 seconds for release-when-ready. The timings are individual trials, not guarantees of a sustained throughput increase.

Compared with release-when-ready, page 1 was identical and none of the 150 scored pages changed Markdown beyond whitespace. Bounding boxes varied slightly (98.6578 vs 98.6604 overall). Eight unscored variants differed beyond whitespace. Seven changed formatting, and page 155 omitted the added “Supplement 5” heading.

Reproduce the comparison with `benchmark/.venv/bin/python benchmark/book.py compare windowcontrol leadready prefill8k prefill8krestore prefill8ktoken`.
