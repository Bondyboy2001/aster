# One model per conversion · 17 December 2026

The main Run control already had Chandra selected on this installation. Document tools → Convert now selects Chandra for Quality, with Fast and Economy still available. Each uses one model for the selection. PDF text extraction has its own tab. The retired router survives only in offline comparisons. No hosted service was changed.

## Local evidence

[Chrome test](chandra.json) selected the default and verified four Chandra choices on a mixed PDF. Separate tests verified Fast on all four pages, manual comparison, a crop, search, export, review, history, and local extraction. These used an isolated fake endpoint. The times do not predict live OCR latency.

[Archived replay](replay.json) uses three passes of each study and the same warning and acceptance rules as Check. A retry replaces a reading only if it is complete, nonempty and has fewer warnings. No controlled Chandra reading triggered a retry. For the 108 published attempts, 27 triggered each alternative in separate simulations.

| Strategy | Controlled /100 | Published /100 | Published replacements |
| --- | ---: | ---: | ---: |
| Retired routing | 99.27 | 94.59 | — |
| Chandra alone | 98.66 | 94.24 | 0 |
| Chandra then Surya | 98.66 | 94.13 | 6 |
| Chandra then LightOn | 98.66 | 93.72 | 9 |

Fewer warnings did not reliably mean better text. Prefer Compare and explicit acceptance to bulk replacement. Results are specific to the archived samples. The [historical per-session estimates](../2026-12-17-quality/presets.jsonl) favor Chandra over starting three models, but actual billing depends on warm workers and job length.

## Ranked opportunities

1. **Show useful text sooner.** For the website, show embedded prose as a temporary preview during OCR with clear labeling. For Modal, test starting the visible page with a smaller initial batch, then filling the queue after the first readable paragraph. The current runner already prioritizes the visible page until its first token or the four-second deadline. The [500-page run](../2026-12-13-chandra-book.md) delivered page one after 46.8 s and finished after 220.3 s. Measure first readable text, page completion, full time and retries separately. Do not save preview text automatically.
2. **Make the normal Run queue the single conversion path.** The tools dialog currently caps at six concurrent reads and must stay open. Run can continue after closing the tab, prioritize the current page, and use up to four workers for large Chandra jobs. Unifying these requires keeping job-specific model choices consistent with edits, cached variants and billing estimates.
3. **Offer a warm session for repeated short runs.** The [current configuration](../../../cloud/modal_chandra.py) scales down after 30 idle seconds. Test an opt-in 120-second idle period with zero minimum workers. At the app's assumed rate of $1.1013 per GPU-hour the extra 90 seconds would cost about $0.028 per worker per fully used idle extension. No benefit on a first cold start. Measure repeat time after 60 and 90 seconds and actual billed cost before deployment.
4. **Keep the four-worker ceiling for now.** In the [160-page scaling study](../2026-12-13-chandra-scaling.md) eight workers finished 11.7 seconds sooner but first result rose from 28.95 to 66.13 seconds and metered cost rose from $0.524 to $0.959. These were historical single trials with different clients and idle settings. Test smaller startup batches before increasing capacity.
