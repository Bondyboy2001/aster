# Aster textbook benchmark · 12 December 2026

**OXR is my first choice for mixed Python and maths.** Chandra is the
runner-up and a useful second read on pages where OXR cuts off a table.
For equation-heavy chapters I would also try LightOnOCR. It matched all
20 equation fragments, and all 30 of its detected CS229 display blocks
parsed in KaTeX. Several engines tied on those fragment checks.

| Engine | Code /30 | Maths /20 | Layout /10 | Median page | Truncated |
|---|---:|---:|---:|---:|---:|
| OXR | 28 | 20 | 10 | 12.9 s | 1 |
| Chandra | 26 | 20 | 10 | 43.2 s | 0 |
| Surya | 26 | 18 | 10 | 15.0 s | 0 |
| LightOnOCR | 24 | 20 | 9 | 39.5 s | 0 |
| Unlimited-OCR-2 | 20 | 20 | 10 | 31.9 s | 0 |
| Xiaomi | 22 | 20 | 7 | 10.1 s | 0 |
| PaddleOCR-VL | 15 | 20 | 8 | 17.5 s | 0 |
| Indra | 13 | 12 | 7 | 1.0 s | 0 |
| OCRia-nano | 12 | 0 | 7 | 2.2 s | 0 |

## What mattered in the output

- On NumPy 162, OXR and LightOnOCR kept the Python loop indented.
  Chandra and Surya kept the lines but flattened the indentation.
  PaddleOCR-VL converted code into a display equation.
- On NumPy 160, OXR cut off the cast table and emitted nested fences.
  On 163 it confused Ikp1 with Mkp1. Check identifiers before using code.
- On CS229 14, OXR matched the update but broke the surrounding LaTeX.
  KaTeX parsed 25 of its 26 detected display blocks across CS229.
  Parsing cannot verify meaning or detect a missing equation.
- On CS229 14, LightOnOCR converted the scatter plot to an invented table.
  Inspect figures in the original PDF.

## Method

Each of nine connected Aster pipelines read the same 20 PDF pages once
from isolated empty caches on Modal. The sample uses PDF positions,
including front matter.

- Guide to NumPy — 50, 64, 145, 147, 158, 160, 162, 163, 234, 266
- CS229 Lecture Notes — 10, 12, 14, 17, 38, 112, 146, 170, 229, 256

The ranking weights code and maths at 40% each, layout at 20%. Each
category uses the fraction of its checks passed. The 60 targeted checks
cover identifiers, expressions, code fences, indentation, equation
fragments, headings, table structure and figure links. Alternate notation
can miss a check. Truncation and KaTeX parsing are reported separately.
Timings exclude warm-up and reflect the engines’ configured concurrency.
This small sample measures the Markdown produced by Aster's adapters,
including their post-processing, on these two books.

Run `python3 scripts/score_textbooks.py` to recheck the saved local report.
