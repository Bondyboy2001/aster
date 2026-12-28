# Technical textbook benchmark

The controlled study uses generated exercises with exact source Markdown.
The 20-page NumPy and CS229 review uses different checks. Keep the two
rankings separate. Reader settings, cache and edited notes are independent
of trial servers.

## Reproduce

Run from the project root. The scripts use Aster’s macOS data folder or
`ASTER_HOME`. A fresh study needs a new data folder with configured engine
connections. The source PDF, raw outputs, annotations and billing snapshots
belong to that folder. Keep them out of version control.

1. Install dependencies with `sh benchmark/setup.sh`. Use Node, Bun, uv,
   Python 3.12, the Modal CLI and a full LaTeX installation. Build the Aster
   release binary and web assets with the normal project build.
2. Generate a fresh PDF and references with
   `benchmark/.venv/bin/python benchmark/generate.py`. Existing trials block
   regeneration. Only trusted exercise source is passed to pdflatex.
3. Check references with
   `(cd benchmark && .venv/bin/python -m unittest test_evaluate)`.
4. Before starting a new paid study, run
   `benchmark/.venv/bin/python benchmark/billing.py --before`.
   For the complete 4,050-read study, run
   `benchmark/.venv/bin/python benchmark/run.py`. Each engine runs three
   passes in series, with engines running concurrently. Each pass uses a
   temporary Aster instance and an empty cache. Rerunning skips finished
   passes and repeats incomplete passes from the beginning.
5. Score finished trials locally with
   `benchmark/.venv/bin/python benchmark/evaluate.py`. This rebuilds
   `study.json` and clears any previously attached cost snapshot.
   Run `benchmark/.venv/bin/python benchmark/billing.py --exclude oxr`
   to attach billing differences for the original study. For another
   study, exclude only engines known to have overlapping traffic.
   Modal app totals may lag. Capture costs after scale-down and before
   unrelated use. Do not update historical costs with later app activity.
6. `bun benchmark/summary.ts` writes `summary.csv` using the UI scoring code.
   Reload the Benchmark tab to see updated trials. Chrome regression tests
   run against the running local app and a populated study with
   `(cd web && bun run playwright test --config playwright.benchmark.config.ts)`.
   The custom-run test stubs OCR and invokes local grading.

## Interpretation

The six dimensions have weights 30, 30, 15, 10, 10 and 5 for maths,
code, prose, layout, tables and figures, and Markdown. Weights are
renormalised across applicable dimensions. A missing or truncated output
scores zero on each relevant dimension. Serious issues cap the affected
dimension on that page at 50. See `web/src/lib/benchmark.ts` for the exact
list. Population standard deviation describes the three observed scores.
First warm-up measures initial health latency, which may include a cold
start. Throughput excludes that delay. Per-page latency and batch
throughput measure different things because concurrency varies by engine.

- Maths uses minimum-cost matching of formula fragments, normalised LaTeX
  similarity, rendered ink overlap and KaTeX validity. Known equivalent
  forms receive full visual credit. A parse cannot establish equality.
- Code compares lexical tokens and indentation depth. Python AST and
  Tree-sitter parse complete examples without executing OCR output. The
  headings on generated pages let the evaluator find unfenced code.
- Prose uses normalised character and word edit distances, word count
  differences and a repeated-passage check. Reading order uses paragraph
  anchors. Flags indicate possible omissions or additions.
- Tables compare row lengths and corresponding cells. Plots use count and
  intersection over union with the bounds of the nonwhite figure content.
  Neither measure establishes that a diagram was understood correctly.
- Heading level and relative hierarchy are distinct. An absolute shift
  can reduce Markdown credit without changing the document outline.
- Review includes formatting flags. The manual correction percentage uses
  only readings explicitly marked Accept or Needs correction. It is
  unavailable until the reviewer has made a decision.

Custom runs reuse the current reference where available. Add or edit one
in Dataset to rescore that page locally. Changing a reference clears its
manual decisions. The controlled study can be restored independently.

## Published paper and consecutive textbook chapters

Benchmark opens **Paper + textbook** directly. This study uses the same Aster
page pipeline as Reader. Aster processes pages independently, then checks
their order, the text near page breaks and three split listings. Use the
engine buttons to compare the source PDF with two consecutive Markdown pages
or export the full paper or both chapters.

Use a fresh data directory with the nine engine connections. After the setup
step above, download the source files and prepare the fixed 36-page PDF.

```sh
dir="${ASTER_HOME:-$HOME/Library/Application Support/aster}/benchmark/published"
mkdir -p "$dir"
curl -fL https://arxiv.org/pdf/1312.6114v11 -o "$dir/paper.pdf"
curl -fL https://arxiv.org/src/1312.6114v11 -o "$dir/paper.src"
curl -fL https://greenteapress.com/thinkpython2/thinkpython2.pdf -o "$dir/book.pdf"
benchmark/.venv/bin/python benchmark/published.py prepare
```

The paper is Kingma and Welling, [Auto-Encoding Variational Bayes](https://arxiv.org/abs/1312.6114).
The textbook is Allen Downey, [Think Python, second edition](https://greenteapress.com/wp/think-python-2e/),
version 2.4.1. Physical PDF pages 183–204 cover chapters 17 and 18.
The equation mapping and typewriter font measurements depend on these editions.

The next command runs paid OCR on all connections. The scoring command
only reads saved outputs and writes the local results.

```sh
ASTER_SUITE=published benchmark/.venv/bin/python benchmark/run.py
benchmark/.venv/bin/python benchmark/published.py
(cd benchmark && .venv/bin/python -m unittest test_published test_evaluate)
```

See the [results and scoring limitations](../docs/notes/2026-12-12-published-study.md).
