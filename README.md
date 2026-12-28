# <img src="web/public/favicon.svg" width="32" height="32" align="top" alt=""> Aster

A local web app that turns maths-heavy PDFs into markdown notes, for people who keep their notes in markdown.

Rust · Svelte · Modal · PDFium

![Aster](docs/screenshot.png)

## What it does

- Reads PDF pages with an OCR model and writes Markdown with figure images.
- Keeps maths as LaTeX and tables as HTML.
- Offers a choice of OCR models, served on Modal.
- Streams progress to the browser, with cancel, resume and a per-page cache.

## Run it

```bash
sh cloud/deploy.sh   # once: deploys the default OCR server on Modal (needs `modal setup` first)
sh start.sh          # builds if needed, starts the server, opens http://localhost:7070
sh check.sh          # lints, tests and type checks
```

Importing a PDF starts the OCR server, which can incur Modal charges. See [docs/usage.md](docs/usage.md) for settings. The scripts assume macOS.

## Layout

| Path | What's there |
|---|---|
| `src/` | Rust server: JSON API, event streams, OCR runner |
| `web/` | Svelte frontend, embedded in the binary |
| `cloud/` | Modal OCR model servers and their deploy script |
| `benchmark/` | Scripts that score the OCR models |
| `docs/` | Design spec, usage and benchmark notes |

## Deploy

```bash
sh cloud/deploy.sh [lighton|oxr|surya|chandra|xiaomi|unlimited|paddle|ocria|indra]
```

## License

MIT, see `LICENSE`.
