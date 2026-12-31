# Aster controlled OCR study · 12 December 2026

**Chandra scored highest. Surya is the practical choice for long books.**
Surya finished within 0.38 points of Chandra at 5.4 times its measured
throughput. Use Chandra for a second reading of difficult code and scans.
For Python transcripts, also check OXR against the original. It preserved
indentation better on the separate [published textbook sample](2026-12-12-textbook-benchmark.md).

| Engine | Score /100 | Run SD | Maths | Code | Pages/min | USD/1k |
|---|---:|---:|---:|---:|---:|---:|
| Chandra | 98.66 | 0.00 | 99.81 | 100.00 | 32.0 | 0.832 |
| Surya | 98.28 | 0.01 | 99.88 | 98.18 | 174.4 | 0.223 |
| Unlimited-OCR-2 | 93.73 | 0.10 | 98.17 | 95.15 | 95.2 | 0.523 |
| OXR | 92.69 | 1.32 | 95.88 | 95.15 | 107.7 | — |
| PaddleOCR-VL | 90.23 | 0.97 | 96.96 | 87.77 | 144.1 | 0.305 |
| LightOnOCR | 81.52 | 0.09 | 98.89 | 50.00 | 36.5 | 0.727 |
| Xiaomi | 79.47 | 0.00 | 97.73 | 59.09 | 184.1 | 0.380 |
| Indra | 63.14 | 0.00 | 61.95 | 50.00 | 183.2 | 0.057 |
| OCRia-nano | 41.64 | 0.00 | 0.00 | 50.00 | 128.1 | 0.083 |

Rescored on 30 December 2026 from the same readings. The evaluator had
counted correct equations stacked in a LaTeX `array` as missing. The fix
raised OXR from 90.22, PaddleOCR-VL from 89.56 and Xiaomi from 76.85. The
other scores and the order did not change.

Each engine read the same 150 pages three times with fresh local caches.
Of 4,050 attempts, 4,047 returned Markdown. On pass three OXR missed
pages 143, 145 and 148 after 12 retries across the pass. These readings
received zero. No successful output carried a truncation flag.

## What to inspect

- On scan 150 Surya read the loop variable i as the digit 1. Compare it
  with Chandra in the first pass. A small character error can break code.
- On C++ page 2 Paddle preserved the indentation but omitted the code
  fence. LightOn lost indentation. OXR placed the include outside its
  fence. Chandra kept the complete block.
- Chandra often promoted the page title to a second-level heading and
  the subsections to third level. It retained the relative hierarchy and
  lost points for absolute levels. Zero automatic review flags does not
  guarantee perfect output.
- OXR flattened the heading hierarchy throughout this set. That alone
  triggers review on every page. Review flags include formatting and
  should not be interpreted as a measured manual correction rate.

## Scope and limitations

This is a controlled exercise book with 30 Python, Rust and C++ examples,
30 derivations, 20 matrix and integral exercises, 15 algorithms, 15 tables,
15 figures, 15 two-column pages and ten simulated scans. Source Markdown
and typeset pages share a generator. Several examples reuse templates.
Automated round-trip checks covered all 150 references. Visual inspection
included the full set in thumbnail sheets and selected enlarged pages.
There was no independent human transcription or line-by-line audit.
The [scoring methodology](../../benchmark/README.md) describes the weights,
penalties and tests. Scores reflect the full Aster pipelines and are
sensitive to the page mix.

Throughput excludes the initial health wait. Initial latency is not a
guaranteed cold start. Prices use measured Modal app-level billing changes
through 14:24 UTC, including available startup and idle costs, scaled to
1,000 attempted pages. They are provisional. OXR shared an endpoint with
an active Reader job and has no isolated price here. Future custom runs
have no automatically attributed bill.
