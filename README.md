# <img src="web/public/favicon.svg" width="32" height="32" align="top" alt=""> Aster

A local web app that turns maths-heavy PDFs into markdown notes, for people who keep their notes in markdown.

Rust · Svelte · Modal · PDFium

![Aster](docs/screenshot.png)

## What it does

- Reads PDF pages with an OCR model and writes markdown with figure images.
- Keeps maths as LaTeX and tables as HTML.
- Search the Model menu by name to choose Chandra, GLM-OCR, Indra, LightOnOCR (default), Nanonets-OCR-s, OCRia-nano, OXR, PaddleOCR-VL, Surya, Unlimited-OCR-2 or Xiaomi on Modal.
- Streams progress to the browser, with cancel, resume and a per-page cache.
- Saves output to a folder you choose.

## Run it

```bash
sh cloud/deploy.sh   # once: deploys the default OCR server on Modal (needs `modal setup` first)
sh start.sh          # builds if needed, starts the server, opens http://localhost:7070
sh check.sh          # formatting, lints, Rust tests, cloud adapter tests (needs uv), UI type check and unit tests
```

Set `ASTER_PORT` to change the port. Set `ASTER_NO_BROWSER=1` to skip opening the browser. The Modal connection is saved under `~/Library/Application Support/aster/`. The scripts assume macOS.

Importing a PDF with uncached pages starts warming the selected OCR engine.
This can incur Modal charges even if you never press Run. All engines scale to zero. Chandra uses a two-minute idle window. Convert continues in the background if you close the browser. A temporary PDF text preview appears on eligible pages while OCR starts.
Other engines use five minutes. To wait until Run before warming,
start the server with `ASTER_PREWARM=0 sh start.sh`. Restart an existing server
to change this setting.

## Layout

| Path | What's there |
|---|---|
| `src/` | Rust server: JSON API, event streams, OCR runner |
| `web/` | Svelte 5 and Vite frontend, embedded in the binary |
| `cloud/` | Modal OCR model servers and their deploy script |
| `resources/pdfium/` | PDFium library, fetched by `scripts/fetch-pdfium.sh` |
| `docs/` | Design spec and benchmark notes |

## Deploy

Each Modal engine deploys with the same script. The name defaults to `lighton`.

```bash
sh cloud/deploy.sh [lighton|oxr|surya|chandra|xiaomi|unlimited|paddle|ocria|indra]
```

## Local converters in Benchmark

The published study includes PyMuPDF4LLM, pdftotext and PDFium.
To reproduce the results, run `sh scripts/setup-direct.sh` with uv and Homebrew installed.

For the [local comparison](http://localhost:7070/?local=1#benchmark),
prepare the published source and evaluator as described in benchmark/README.md,
then run `benchmark/.venv/bin/python benchmark/direct_bench.py`. This replaces
three local trials per converter and regrades the existing published trials
without calling OCR. Timings include interpreter startup and JSON output,
excluding browser transfer. Word recall uses the PDF text layer itself,
so it cannot measure errors already present in that layer.

## Modal credits

The header estimates remaining monthly credits for the active Modal CLI workspace.
It subtracts applied credits reported by `modal billing summary --json` from the
Starter allowance of $30. Set `ASTER_MONTHLY_CREDITS` in USD for another allowance.
Usage can lag and extra credit grants are excluded. Visible tabs refresh every two
minutes. No OCR container is needed for this check.

## License

MIT, see `LICENSE`.
