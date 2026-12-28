# Using Aster

## Settings and warming

Set `ASTER_PORT` to change the port. Set `ASTER_NO_BROWSER=1` to skip opening the browser. The Modal connection is saved under `~/Library/Application Support/aster/`. The scripts assume macOS.

Importing a PDF with uncached pages starts warming the selected OCR engine.
This can incur Modal charges even if you never press Run. All engines scale to zero. Chandra uses a two-minute idle window. Convert continues in the background if you close the browser. A temporary PDF text preview appears on eligible pages while OCR starts.
Other engines use five minutes. To wait until Run before warming,
start the server with `ASTER_PREWARM=0 sh start.sh`. Restart an existing server
to change this setting.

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
