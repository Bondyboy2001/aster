# Chandra OCR 2 on Modal · 13 December 2026

Four A10Gs saved 72.7 seconds over two for roughly $0.22 extra on 160 pages. Eight saved a further 11.7 seconds for $0.44 extra.

| A10Gs | In flight | First result (s) | Total (s) | Pages/min | Session USD | Score /100 |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 16 | 34.53 | 313.052 | 30.7 | 0.2051 | 98.66 |
| 2 | 32 | 30.24 | 180.175 | 53.3 | 0.3037 | 98.66 |
| 4 | 64 | 28.95 | 107.508 | 89.3 | 0.5240 | 98.66 |
| 8 | 160 | 66.13 | 95.801 | 100.2 | 0.9593 | 98.66 |

One completed trial per row, each starting with zero running containers and empty local caches. Times include warm-up. Session costs are changes in Modal’s app-level usage report through shutdown, including the five-minute idle window and delayed charges, before credits. The four-worker run increased cumulative reported usage from $0.67763591 to $1.20160948.

The first two trials used one Aster process. The four-worker trial used four isolated processes taking every fourth page, each with 16 requests in flight. Modal logged 50, 43, 38 and 29 successful requests across the four containers. The cap was restored to two after shutdown.

All runs used the same 160-page PDF (BLAKE3 prefix 21888bf3bfa64452). Aster scored the 150 reference pages from the controlled study. Ten labelled variants contributed to timing only. No failed, retried or truncated pages. The four-worker run differed in Markdown only in trailing whitespace on page 12. Bounding boxes varied slightly.

The harnesses are in [chandra_scaling.py](../../benchmark/chandra_scaling.py) and [chandra_four.py](../../benchmark/chandra_four.py). The latter temporarily raises the deployed app’s worker cap and incurs GPU charges.


## Eight-worker trial

Using `chandra_four.py --workers 8 --full --prepare`, ten independent clients each submitted 16 pages. Starting all workers and releasing the temporary minimum took 40.722 seconds, included in the total above. The remaining 55.079 seconds include the client health checks, rendering, transfer and OCR. Modal recorded exactly 20 successful page requests per GPU. Compared with four GPUs, only trailing whitespace on page 12 changed in Markdown. All workers stopped. Verified a zero minimum, two maximum and 300-second idle window.

The final run increased Modal’s app-level meter from $2.93777161 to $3.89710424. Two exploratory runs were excluded from the table. At 128 requests in flight seven containers started, five HTTP 408s left 155 completed pages, and the session cost about $0.814. With 160 requests and automatic scaling, eight containers started but only seven handled requests. That run finished all pages in 95.839 seconds for about $0.922 including a late billing adjustment. Total metered usage for the three attempts was about $2.70 before credits. Costs come from app-level deltas and can include delayed charges or overlapping use.
