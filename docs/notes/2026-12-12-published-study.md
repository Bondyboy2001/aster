# Aster · Paper + textbook · 12 December 2026

[Open the comparison in Aster](http://localhost:7070/?study=published#benchmark) · [Per-pass measurements](2026-12-12-published-study.csv)

The test covers all 14 pages of Kingma and Welling’s [Auto-Encoding Variational Bayes](https://arxiv.org/abs/1312.6114v11) and chapters 17–18 of Allen Downey’s [Think Python, second edition](https://greenteapress.com/wp/think-python-2e/), printed pages 161–182. All nine engines read the same 36 pages three times with separate Aster caches.

| Engine | Overall | Paper | Book | Full math groups /90 | Code text | Fenced + indented | Exact joins /9 | Same Python tree /9 | Pages/min |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Chandra | 94.24 | 98.83 | 89.66 | 87 | 99.61 | 89.85 | 3 | 3 | 16.1 |
| Surya | 89.77 | 98.74 | 80.81 | 84 | 98.84 | 71.99 | 0 | 0 | 91.9 |
| OXR | 88.02 | 98.68 | 77.36 | 89 | 95.78 | 62.58 | 0 | 0 | 65.6 |
| Unlimited-OCR-2 | 79.28 | 99.71 | 58.84 | 90 | 96.98 | 0.00 | 0 | 0 | 48.2 |
| Xiaomi | 78.93 | 99.01 | 58.84 | 87 | 96.93 | 0.00 | 0 | 0 | 93.6 |
| LightOnOCR | 77.87 | 97.69 | 58.06 | 86 | 90.43 | 0.00 | 0 | 0 | 16.1 |
| PaddleOCR-VL | 75.93 | 93.91 | 57.96 | 77 | 96.81 | 0.00 | 0 | 0 | 65.6 |
| Indra | 67.57 | 90.84 | 44.31 | 21 | 21.91 | 0.00 | 0 | 0 | 144.4 |
| OCRia-nano | 41.57 | 41.17 | 41.97 | 0 | 10.21 | 0.00 | 0 | 0 | 82.6 |

972 of 972 reads returned nonempty Markdown. 0 flagged as truncated. Throughput excludes measured warmup. Scores are percentages except for counts and speed.

## What to inspect

- On textbook pages 167–168, compare the indentation of the continuation of `histogram`. In the first pass Chandra aligned `else` with the loop. The source aligns it with the inner `if`. Both forms parse, with different behavior.
- On pages 174–175, Chandra preserved the continuation of `Deck.__str__` on its first pass. Surya shifted the continuation to the left margin. The last split on pages 179–180 is `process_word`.
- For the paper, inspect pages 3–5 and appendices on pages 10–14. A single character can matter even when two formulas have very high similarity.

## Scoring

Both documents have equal weight. Each uses 30% ordered word recall and 10% page continuity. The latter looks for at least five of six edge words in order within the nearest 100 words on both sides of each of 34 interior breaks. Aster sends pages independently. Download concatenates their raw Markdown.

The paper adds 60% average similarity across 30 display groups extracted from the authors’ LaTeX. We compare each normalized group to the closest sequence of KaTeX-compatible math on its page using character overlap in order. Full matches count exact normalized substrings. Formatting, braces and some notation differences are ignored. This can hide grouping errors, and equivalent expressions may score differently.

The textbook adds 20% exact trimmed listing lines and 30% exact lines inside Markdown fences with indentation preserved. Both use ordered recall averaged over the 17 pages with listings. The 233 nonblank monospaced lines include prompts, comments and printed output. Three listings split across pages contribute 5% for exact fenced lines and 5% for matching Python syntax trees after joining the adjacent fences. No OCR code was executed.

The metrics favor copyable fenced Python. An engine can recover nearly all the text and still score zero on fencing. Repeated passes test stability on these two digital PDFs. They do not establish performance on unrelated books, scans or other languages. [Reproduction instructions](../../benchmark/README.md).
