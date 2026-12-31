# Using Aster

## Settings and warming

Set `ASTER_PORT` to change the port. Set `ASTER_NO_BROWSER=1` to skip opening the browser. Each model's connection is saved under `~/Library/Application Support/aster/` (`~/.local/share/aster/` on Linux).

On Linux, `start.sh` sets Aster up as the systemd user service `aster`, which starts at login. `systemctl --user status aster` shows it, and it logs to `~/.local/state/aster/aster.log`.

Importing a PDF with unread pages starts the selected model, so it is ready when you press Run. To start it only on Run,
use `ASTER_PREWARM=0 sh start.sh`. Restart a running server to change this. Convert continues in the background if you
close the browser. A temporary preview of the PDF's own text appears on eligible pages while the model starts.

## Syncing from the Mac to Linux

`scripts/sync-from-mac.py` copies documents, finished pages and page edits from the Mac over `ssh mac`, and restarts Aster when something new arrived and it isn't converting. The user timer `aster-sync.timer` runs it every 10 minutes; `systemctl --user start aster-sync` runs it now and `journalctl --user -u aster-sync` shows what it did. It is one way: nothing goes back to the Mac, and nothing deleted on the Mac is deleted here.

## The models on this computer

On Linux with an NVIDIA card, `sh scripts/setup-ocr-local.sh` installs every model here and connects Aster to it; name some (the keys of `models/pins.json`, such as `surya chandra`) to set up just those. All of them take about 35 GB: weights in `~/.cache/huggingface`, the rest in `~/.local/share/aster-local`. The first request starts a model, usually in 15 to 60 seconds; after 5 minutes without a request it stops and frees the graphics card. `journalctl --user -u aster-surya-server` (or another key in place of `surya`) shows its log. Run the setup again after changing `scripts/ocr-local.py` or updating the graphics driver: it compiles for the card ahead of time.

Chandra needs most of a 16 GB card and runs alone; the others can share it when there is room. Xiaomi checks the equations in what Chandra read, and takes its turn once Chandra has finished: the pages show at once, and are updated at the end. A model asked for while there is no room waits for the one reading to finish, and an idle one is stopped to make room.

To undo one (`surya` here): `systemctl --user disable --now aster-surya.socket`, then delete the `aster-surya*` units in `~/.config/systemd/user` and `~/.local/share/aster/surya.json`.

### Using them from the Mac

`sh scripts/share-ocr-local.sh`, run on the Linux PC, passes the models on to its Tailscale network and writes their connections on the Mac (`ssh mac`). Nothing is public, and each request needs the key. Restart Aster on the Mac afterwards. The PC has to be on and awake; otherwise the Mac shows "Server unreachable" and its pages stay queued. Both computers can read at once: pages share the card.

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
