# Random navigation in Chrome · 17 December 2026

Aster now draws completed Markdown immediately, cancels an obsolete scheduled draw and keeps the existing throttle for live OCR. In books with at least 64 pages, Go to page prepares one extra cached destination as the number changes. Submitting reuses a pending read. Changing or cancelling the number drops the preview outside the normal window. Typing may read intermediate numbers from the local cache. It never schedules conversion.

## Measurement

Each pass uses an isolated Aster home, simulated OCR, the release server and built UI. Chrome opens 100-, 500- and 1,000-page generated books. For each size it jumps to the end, midpoint and page 10, advances through page 15 and makes 12 further nonadjacent jumps. The script checks the heading after every move, verifies prefetch through page 18 and checks chapter and full book exports. Initial page and index byte counts stayed the same.

Tables show before → after in milliseconds. DOM time starts on Enter and ends when Chrome inserts the correct Markdown heading. This measures content readiness, excluding the physical display refresh and PDF canvas completion. Locator time starts before Playwright sends Enter and ends when its visibility check succeeds. This includes automation overhead and retries. The first three locator measurements per book preserve the original P2 comparison. The last column includes time since the final input event, where available. A negative responseMs in the raw data means the local fetch finished before Enter.

## Repeat session

Three trials per build, alternating the order between pairs. Each build had 135 random jumps and 45 adjacent turns. [Before](2026-12-17-navigation-repeat-before.jsonl) · [After](2026-12-17-navigation-repeat-after.jsonl)

| Pages | DOM median | DOM p95 | Adjacent median | Locator median | First three locator median | Last digit to DOM median |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 24.9 → 11.4 | 31.6 → 12.4 | 8.5 → 1.6 | 50 → 28 | 34 → 30 | 28 → 13.8 |
| 500 | 25.9 → 11.4 | 32.9 → 12.5 | 9.9 → 1.8 | 71 → 29 | 32 → 30 | 28.4 → 13.9 |
| 1000 | 26.1 → 11.3 | 34.3 → 12.5 | 9.2 → 1.9 | 52 → 29 | 52 → 30 | 28.3 → 13.8 |
| All | 25.6 → 11.4 | 33.3 → 12.5 | 9.2 → 1.8 | 54 → 29 | 34 → 30 | 28.2 → 13.8 |

## Typed page numbers

One pass per build with 50 ms between key events. The reader has time to prepare the destination before Enter. [Before](2026-12-17-navigation-typed-before.jsonl) · [After](2026-12-17-navigation-typed-after.jsonl)

| Pages | DOM median | DOM p95 | Adjacent median | Locator median | First three locator median | Last digit to DOM median |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 20.6 → 2.1 | 30.6 → 3.1 | 3.6 → 1.9 | 32 → 9 | 32 → 9 | 76 → 57.2 |
| 500 | 17 → 2.2 | 33.7 → 3.1 | 4.4 → 2 | 34 → 9 | 36 → 10 | 73.8 → 57 |
| 1000 | 21 → 2.1 | 33 → 3.8 | 4.8 → 2.1 | 32 → 9 | 32 → 9 | 75.5 → 57.1 |
| All | 19.6 → 2.1 | 33 → 3.1 | 3.8 → 2 | 33 → 9 | 33 → 9 | 75.2 → 57.1 |

## Initial session

Three trials per build in a separate session. Results are kept separate because frame timing and automation overhead varied between sessions. Direct heading readiness improved consistently. The original 500-page locator median remained at 79 ms in this session. The intermediate build with immediate drawing alone measured 28 ms across all sizes for DOM readiness. [Before](2026-12-17-navigation-before.jsonl) · [Immediate drawing only](2026-12-17-navigation-draw.jsonl) · [After](2026-12-17-navigation-after.jsonl)

| Pages | DOM median | DOM p95 | Adjacent median | Locator median | First three locator median | Last digit to DOM median |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 57.9 → 27.4 | 61 → 28.7 | 25.3 → 1.8 | 81 → 79 | 83 → 30 | — |
| 500 | 57.9 → 27.4 | 59.7 → 28.6 | 25.1 → 1.9 | 81 → 79 | 82 → 79 | — |
| 1000 | 58.7 → 27.6 | 60.8 → 28.7 | 25.4 → 2 | 81 → 79 | 81 → 79 | — |
| All | 58.3 → 27.5 | 60.8 → 28.7 | 25.2 → 1.9 | 81 → 79 | 82 → 32 | — |

## Run locally

From the project root with the benchmark environment and Chrome installed, run these commands for each build. Redirect output to separate files for comparisons.

```sh
(cd web && bun run build)
cargo build --release
for i in 1 2 3; do benchmark/.venv/bin/python benchmark/reader.py; done > /tmp/aster-jumps.jsonl
ASTER_TYPED_JUMPS=1 benchmark/.venv/bin/python benchmark/reader.py > /tmp/aster-typed.jsonl
python3 benchmark/navigation.py /tmp/aster-jumps.jsonl /tmp/aster-typed.jsonl
```
