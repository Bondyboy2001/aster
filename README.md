# <img src="web/public/favicon.svg" width="32" height="32" align="top" alt=""> Aster

**Turns maths-heavy PDFs into Markdown notes, keeping the maths as LaTeX.**

Most PDF converters mangle equations. Aster reads each page with an OCR model and writes clean Markdown: maths stays as LaTeX, tables stay as HTML, figures come across as images. It is built for people who keep their notes in Markdown and read a lot of papers.

Rust · Svelte · vLLM · PDFium

![Aster](docs/screenshot.png)

## Highlights

- **Maths survives.** Equations come out as LaTeX and tables as HTML, not as broken plain text.
- **The best OCR models, on your own computer.** Chandra for accuracy, Surya for speed and MinerU for dense formulas, with Xiaomi checking Chandra's equations. They were chosen from sixteen by the benchmark scripts in `benchmark/`.
- **Streaming progress.** Pages stream to the browser as they finish, with cancel, resume and a per-page cache, so a long paper never starts from scratch.
- **Local first.** The app and the OCR models run on your own computers. No page goes to an outside service.

## How it works

A Rust server renders PDF pages with PDFium and sends them to an OCR model served by vLLM on a Linux PC with an NVIDIA card, with streaming responses, retries and per-page caching. A model starts with the first page and stops when idle, which frees the card. The Svelte frontend is embedded in the binary, so the whole app is one executable plus the model server.

## Run it

```bash
sh scripts/setup-ocr-local.sh  # once, on Linux with an NVIDIA card: installs the OCR models
sh start.sh                    # builds if needed, starts the server, opens http://localhost:7070
sh check.sh                    # lints, tests and type checks
```

`sh scripts/share-ocr-local.sh` lets a Mac use the same models over Tailscale. See [docs/usage.md](docs/usage.md) for settings. `start.sh` and `check.sh` run on macOS (Apple silicon) and Linux (x86-64); on Linux `start.sh` also starts Aster at login.

## Layout

| Path | What's there |
|---|---|
| `src/` | Rust server: JSON API, event streams, OCR runner |
| `web/` | Svelte frontend, embedded in the binary |
| `models/` | The OCR models' pinned versions and the servers in front of some of them |
| `scripts/` | Setting up and sharing the OCR models, syncing, upkeep |
| `benchmark/` | Scripts that score the OCR models |
| `docs/` | Design spec, usage and benchmark notes |

## Deploy

Nothing is hosted. `sh start.sh` builds and restarts Aster on the computer it is run on, and `sh scripts/setup-ocr-local.sh [surya] [chandra]` does the same for the models.

## License

MIT, see `LICENSE`.
