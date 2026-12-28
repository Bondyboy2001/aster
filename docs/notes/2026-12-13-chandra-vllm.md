# Chandra vLLM tuning on Modal · 13 December 2026

## Isolated A10G

Increasing the maximum simultaneous sequences from 16 to 32 saved 47 seconds on 160 pages at the same 2,048-token scheduling budget. First results took 17 seconds longer. The scheduler budget controls how many tokens vLLM processes in one step. The per-page output limit remained 12,288 tokens.

| Sequences | Tokens per step | First result | All 160 | Pages/min | Score /100 |
|---:|---:|---:|---:|---:|---:|
| 16 | 2,048 | 25.6 s | 309.3 s | 31.0 | 98.66 |
| 32 | 2,048 | 42.8 s | 262.2 s | 36.6 | 98.66 |
| 16, extra queue | 2,048 | 25.9 s | 305.0 s | 31.5 | 98.66 |
| 16, extra queue | 8,192 | 25.6 s | 298.5 s | 32.2 | 98.66 |
| 32 | 8,192 | 42.4 s | 254.1 s | 37.8 | 98.66 |

Each row is one trial using an empty Aster cache and a separate single A10G running vLLM 0.25.1. Timing starts after the ephemeral server answers health, excluding 217–250 seconds of initial loading and compilation. The extra-queue trials let Aster dispatch 64 requests to a server processing at most 16 sequences. The other rows matched client concurrency to the sequence limit. The 8,192-token advantage at 32 sequences was about 3% in a single run. We kept 2,048 to limit prefill memory use.

The five trials used the same [scaling PDF](2026-12-13-chandra-scaling.md), model revision, BF16 weights, original prompt, sampling settings, image resolution and context length. Aster graded 150 reference pages and compared Markdown across all 160. No failures, truncations or retries. With matched request limits at 2,048 tokens, only whitespace differed on pages 6, 18 and 27. Box coordinates varied. Scores rounded to two decimals do not guarantee identical future results.

The [Modal harness](../../cloud/chandra_tune.py) launches a temporary server and invokes the [Aster client](../../benchmark/tune.py). Set TUNE_SEQS and TUNE_TOKENS before running it. The [grader](../../benchmark/grade_tune.py) uses Aster’s standard scores. The five trial apps used about $0.76 before credits.

## Deployed Chandra with a four-GPU cap

These timings start with zero workers and include startup, rendering and transfer. The earlier four-GPU test used four clients sending 16 requests each. The tuned tests use a single release build of Aster sending up to 128 requests. This comparison measures the overall change. It cannot isolate the effect of vLLM alone.

| Run | First result | All 160 | Pages/min | Retries | Score /100 |
|---|---:|---:|---:|---:|---:|
| Earlier 16 sequences | 29.0 s | 107.5 s | 89.3 | 0 | 98.66 |
| 32 sequences, snapshot creation | 157.1 s | 251.0 s | 38.2 | 0 | 98.66 |
| 32 sequences, snapshot restore 1 | 48.2 s | 111.3 s | 86.2 | 32 | 98.66 |
| 32 sequences, mixed restore and creation | 47.3 s | 106.3 s | 90.3 | 1 | 98.68 |

The first trial spent 111.4 seconds on its initial health check. Three workers handled 80, 68 and 12 pages. The next trial restored four workers, with the first ready in 6.3 seconds. They handled 53, 36, 35 and 36 pages. One worker returned all 32 HTTP 408 responses. Aster retried them successfully. Modal usage rose by approximately $0.19 for that run including shutdown. The earlier $0.52 run had a 300-second idle window compared with 30 seconds now, so the cost difference cannot be attributed to vLLM.

The last trial restored three workers and started creating a snapshot on the fourth. The three handled 58, 53 and 49 pages. One request needed a retry. No pages failed or were truncated in any trial. Compared with the earlier four-GPU output, the full restore changed only whitespace on pages 12 and 27. The last trial changed whitespace on page 12 and used equivalent inverse tangent notation on page 78. Bounding boxes varied.

The two faster trials bracket the old time by −1.1% and +3.5%. There is no clear end-to-end speedup at 160 pages. The deployed setting favors sustained throughput on longer jobs, an expectation based on the isolated runs that still needs validation on longer books. Jobs under 160 uncached pages retain the 16-request cap.
