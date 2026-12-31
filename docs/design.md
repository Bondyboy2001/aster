# Aster — local web app

Status: approved in chat by Harry, 2026-10-16. Updated 2026-10-17: the
filmstrip and the Settings dialog were removed and a Model choice added to
the toolbar. Updated 2026-12-30: the models run on Harry's Linux PC. They ran on
Modal before, and everything for that was removed.

## Intent

Turn maths-heavy PDFs (papers, textbooks) into markdown notes with
OCR models running on Harry's Linux PC, from a small app in the
browser at **http://localhost:7070**, completely separate from Orchid. Nothing
heavy runs on the Mac. Output lands as `.md` + figure images in a folder Harry
picks (default: his Obsidian vault), so Orchid/Obsidian just see new notes.

## What carries over (first built and tested in Orchid)

Orchid's OCR modules: `pdf.rs` (pdfium render without annotations, page keys), `post.rs`
(grounding → markdown, figures, maths, tables, repetition guard), `client.rs`
(streaming OpenAI-compatible client, /health warm-up, retries), `config.rs`
(0600 connection file), `cache.rs` (per-page cache), `queue.rs` (jobs,
persistence), `runner.rs` (orchestrator: 32 in flight, shared warm-up, focus,
token batching, resume, cancellation). Settings (MinerU): prompt `grounding`, max_side
2048, max_tokens 6144, 32 pages in flight, figure label `image`.

Removed vs Orchid: vault ties, renames/forget of vault paths, Tauri commands
and channels.

## Architecture

```
Browser (Svelte 5 + Vite, pdf.js, KaTeX)  ⇄  aster (Rust, axum, 127.0.0.1:7070)  ⇄  the PC (vLLM: Surya, Chandra, MinerU)
           fetch + SSE                         one binary, web UI embedded              HTTP + SSE, over Tailscale from the Mac
```

- One Rust binary `aster` (the Cargo workspace root is the repo root),
  binds **127.0.0.1:7070 only**, serves the built UI (embedded with
  `rust-embed`) and a JSON API. `sh start.sh` builds if needed, starts it and
  opens the browser. A UI-only change doesn't re-embed the UI and rebuild the
  binary: `start.sh` builds the UI with Vite and serves it from `web/dist` on
  disk (`ASTER_WEB_DIR`); a Rust change rebuilds the binary with the
  current UI embedded, as a shipped build has it.
- Documents: an uploaded PDF is stored once by content hash in
  `~/Library/Application Support/aster/docs/<id>.pdf` (+ `<id>.json` with
  its original name, page count, added time, and the OCR models that have
  saved conversions for it). `id` = first 16 hex of blake3.
- Durable conversions: `~/Library/Application Support/aster/pages/` (migrated
  automatically from legacy `~/Library/Caches/aster/pages/` on startup so
  system cache cleanup cannot wipe conversions); rebuildable page keys stay in
  `~/Library/Caches/aster/keys/`. Jobs
  `~/Library/Application Support/aster/jobs.json`. Connection
  `~/Library/Application Support/aster/ocr.json` (0600); on first run, if
  missing, copy from `~/Library/Application Support/dev.orchid.app/ocr.json`.
  `scripts/setup-ocr-local.sh` writes the PC's connections and
  `scripts/share-ocr-local.sh` the Mac's. Settings (output folder, engine)
  `~/Library/Application Support/aster/settings.json`, default output
  folder from Orchid’s `default-vault.json` with the legacy Obsidian folder as fallback.
  Whole-document saves use the leading page-one H1 as the filename and omit
  it from the note body. Without a title the PDF filename supplies the name.
  The UI doesn't change the folder; edit the file or `PUT /api/settings`.
- The API key never goes to the browser or logs.

### Engines

The Model menu lists engines alphabetically and focuses a case-insensitive
name search. Enter picks the first result and Escape cancels. The selection
is stored in `settings.json` under `engine` (`"surya"` by default). Each is one row of
`ENGINES` in `src/engine.rs` (label, model, note label, pages in flight,
connection file), which the UI reads from `GET /api/engines`.

They run on the Linux PC, each as a systemd
user socket that starts its server on the first request and stops it after 5
idle minutes (`scripts/ocr-local.py`; versions and ports in `models/pins.json`).
Each is vLLM alone, but for MinerU. Models take turns on the graphics card: one that needs
more room than is free waits for the others to finish their pages.

Twelve more were tried and removed on 2026-12-31, as none beat these four:
LightOnOCR, OXR, Unlimited-OCR-2, PaddleOCR-VL, DT-OCR, dots.mocr, OCRia-nano,
OCRia-1, GLM-OCR, Nanonets, Indra and Granite Docling. The nearest was OCRia-1,
level with Chandra on a code book (88.5 against 88.9) but slower and without
figures. Old studies in `docs/notes` still name them.

- **MinerU** (`mineru`, added 2026-12-31):
  [opendatalab/MinerU2.5-Pro-2605-1.2B](https://huggingface.co/opendatalab/MinerU2.5-Pro-2605-1.2B)
  behind `models/mineru_server.py`. Its own client (`mineru-vl-utils`) finds the
  regions of a page, then reads each. The model holds 8,192 tokens at most.
  Strong on the maths of a real paper (99.8), but it takes some code listings
  for pictures (at least 5 of a code book's 186 pages), and their text is lost.
- **Surya** (`surya`) and **Chandra** (`chandra`), added 2026-10-29: Datalab's
  `datalab-to/surya-ocr-2.5` (0.7B, 32 pages in flight) and
  `datalab-to/chandra-ocr-2` (4B, 32 pages in flight), each vLLM alone.
  When a Chandra run starts with no pages in flight, the first
  queued page gets priority. The other pages prepare in parallel and wait
  for the shared health check.
  When a viewer is waiting, followers start after the first token or
  600 ms from the first upload, whichever comes first. A shared four-second
  fallback prevents a stalled first render from holding every other
  upload. The reader draws the opening on
  animation frames and then returns to its normal 90 ms throttle.
  Navigating away or the last subscriber disconnecting
  releases the hold. Jobs with no subscriber skip the hold entirely.
  Chandra can start 16 uploads immediately and replenishes one upload
  slot every 80 ms. At most 16 requests can be waiting for response
  headers. Each header response frees a slot while the page streams.
  Cancellation and network errors also release the slot. Both
  read a whole page in one request with the prompt Datalab's client sends and
  answer in HTML layout divs with 0–1000 boxes (Surya 2.5 in a compact token
  form). `src/ocr/datalab.rs` and `src/ocr/client.rs` send each model's prompt
  and sampling/stop settings, stream the reply live while cutting off
  repetition loops, retry once at 0.2 more temperature and top_p 0.95 (as
  Datalab's clients retry; a page that loops again keeps its text up to the
  loop and ends `length`, as does one that hits the 12288-token budget twice),
  and turn the HTML (decoding Surya 2.5's compact format and merged table
  cells) into grounding blocks in Rust: markdown via Chandra's Markdownify
  rules (titles `# `, maths `$` / `$$`, tables HTML with their maths in `$`),
  pictures `![image](box)` for the app to crop, page headers and footers left
  out. Read again's temperature is passed on.
- **Xiaomi** (`xiaomi`, added 2026-10-30): `xiaomi-research/Xiaomi-OCR-0`
  (0.8B, Qwen3.5, Apache-2.0) behind vLLM, 32 pages
  in flight, connected through `xiaomi.json`. `src/ocr/xiaomi.rs` and `src/ocr/client.rs` read a whole
  page the way Xiaomi's own pipeline does (its whole-page prompt, the page at
  most 2048 px a side, top_p 0.8, thinking off)
  and answer with its markdown as one block with no box: maths in `\(` / `\[`
  (the app makes them `$` / `$$`), tables in OTSL made HTML in Rust, headers
  and footers left out by the prompt. No boxes, so no figures and no
  line-to-box links. The reply is streamed live and cut off at a loop as
  Surya's is, then asked once more with a presence penalty of 1.5 (Xiaomi's
  own retry); a page that loops again, or hits the 8192-token budget twice,
  ends `length`. Read again's temperature is passed on. Xiaomi's optional
  region mode (a PP-DocLayoutV3 layout pass, which would give boxes and
  figures) isn't used.
- **The same output from every engine**: rules that aren't about one model's
  reply format belong in `src/ocr/post.rs`, which every page goes through, not
  in an adapter. A `code` block is fenced unless it is already (one set with
  maths keeps its lines with hard breaks instead, as maths doesn't render in a
  fence), and an equation number that is a text block of its own beside a
  display equation becomes that equation's `\tag`. Engines that give no blocks
  (Xiaomi) are not covered by these two. Pages already saved
  keep their text until read again.
- `models/adapter.py` is the API in front of MinerU: its auth, health and SSE
  reply, request parsing, the grounding line, the streaming loop that cuts a
  reply off at a loop, and the retry once a reply is cut short. The reply starts
  at once with keepalive comments while the page is read, and reports a failed
  read as an error event. For Surya, Chandra and Xiaomi the prompt, parsing, loop
  detection and retry logic are in Rust (`src/ocr/datalab.rs`,
  `src/ocr/xiaomi.rs`). `adapter.py` imports only fastapi, httpx and uvicorn.
- The runner rechecks health after 20 seconds of silence.
- Importing a PDF with uncached pages warms the selected engine. Concurrent
  pages share the warm-up. Set `ASTER_PREWARM=0` at server start to defer it
  until Run. Fully cached imports never request a warm-up.
- Code indentation comes from the PDF, for every engine (`src/ocr/indent.rs`).
  A model sees one page at a time, so code carried over from the page before
  often comes back at the left margin. Where the PDF has its text, each line's
  position in the fixed-width font gives its indent. Notes in the margin
  beside a listing are not part of it and don't end it. Only the leading spaces
  of lines in fenced code change, and only when at least 80% of the fence's
  lines are found on the PDF page. The indents are kept in `indent.json`
  beside the page, whose `page.md` stays as the model wrote it, and are applied
  when the page is read. Pages saved before are measured when first opened.
  Deleting `indent.json` has the page measured again. Scans, code
  in an ordinary font and engines that don't fence code are not helped.
- Misread characters in that code come from the PDF too (`src/ocr/misread.rs`).
  A PDF can also be wrong (a font stored badly, or characters missing), so a
  difference is taken from it only when it and the model normally agree, in
  this document, on every character involved. A line is corrected whole or
  not at all, spaced as the PDF draws it. It is left alone if a difference is
  longer than three characters, touches a single quote, or adds or drops
  letters or digits at an end of the line. What a document has shown builds up in memory
  as its pages are measured. The corrected lines are in `indent.json` as well.
- Algorithms from Chandra and Surya (`Steps` in `src/ocr/datalab.rs`) become a
  paragraph with a hard break after each line, one set of line numbers and
  no-break spaces for the indent, which markdown keeps. The models give them
  as a list whose items start with `1:`, or as preformatted text; the latter
  counts as an algorithm when most lines start with `1:` and at least a quarter
  have maths, which a code block would show as LaTeX. Other lists whose items carry their
  own number (`2.`, `(1)`, `[9]`) aren't numbered again, and code blocks keep
  every space. `page.md` holds the result, so this applies to pages as they
  are read.
- A page Chandra reads that has display equations is read by Xiaomi as well, if
  that is connected, and takes its equations (`src/ocr/maths.rs`). On 975
  equations from 47 papers this took Chandra's real mistakes from 91 to 43 and
  its exact matches from 86.8% to 93.9%. A vote of three models did better on
  the papers it was designed on, but not on new ones. Equations are matched in
  order by their symbols, and one is replaced only where both readings clearly
  have the same one, the LaTeX is whole, and no piece or printed number would
  be lost. Prose, inline maths, code and figures stay Chandra's.
- The page is shown first (`pageDone`) and again once its equations are
  checked. Pages being checked don't count against Chandra's pages in flight,
  but the job ends only when they are done. On one graphics card Xiaomi starts only once
  Chandra has finished, so pages wait for it as long as others are being read,
  and 5 minutes more. If Xiaomi can't be reached, fails
  twice or answers nothing, the page stays as it is, and the log says so.
  The replaced lines are kept in `maths.json` beside the page, whose `page.md`
  isn't changed, and Xiaomi's reading is cached as its own page. Pages saved
  before are not checked until they are read again. Benchmarks don't do this:
  they measure one engine.
- Switching engines (`POST /api/engine`) loads the selected connection and
  requeues pages in flight. Each engine keeps its own durable saved pages,
  keyed by model, and each document records which model(s) converted it. The
  sidebar and page bar show the model badge, and opening a document converted
  under another model automatically switches to that model when idle so
  conversions never appear lost. The Connect form can save a connection for
  any engine.

## API (contract between server and UI)

All JSON, camelCase. Errors: HTTP 4xx/5xx with `{ "kind": string, "message": string }`.
The UI's copy of the types below is generated from the server's own types with
ts-rs (`src/wire.rs`, written by `cargo test` into `web/src/lib/generated/`):
the two can't drift.

| Method | Path | Body → Response |
|---|---|---|
| GET | `/api/status` | → `OcrStatus` = `{state:"notConnected"} \| {state:"connected"} \| {state:"warming"} \| {state:"unreachable", message, refused: bool}` |
| POST | `/api/connect` | `{url, key}` → `OcrStatus` (checks `/v1/models`, saves to the chosen engine's file: `surya.json`, `chandra.json`, `xiaomi.json` or `mineru.json`) |
| GET/PUT | `/api/settings` | `{outputDir, engine}` (`engine`: `"surya" \| "chandra" \| "xiaomi" \| "mineru"`; a PUT changes only the folder; the UI only reads it) |
| POST | `/api/engine` | `{engine}` → `OcrStatus` (loads the connection, switches the runner, saves) |
| GET | `/api/engines` | → `{id, label, about, readAgain, connected}[]` (the Model menu: `about` for its tooltip; `readAgain` false for MinerU) |
| POST | `/api/docs?name=<file name>` | raw PDF bytes (`application/pdf`) → `Doc` |
| GET | `/api/docs` | → `Doc[]` newest first |
| DELETE | `/api/docs/:id` | → 204 (stops its job, removes stored PDF; cache kept) |
| GET | `/api/docs/:id/file` | → PDF bytes |
| GET | `/api/docs/:id/index` | → `PageIndex` with completed, edited and truncated page numbers |
| GET | `/api/docs/:id/pages` | → `OcrPage[]` cached pages with edits applied, optionally restricted to `?from=11&to=20` inclusive |
| GET | `/api/docs/:id/pages/:n` | → one cached page with edits applied, or null |
| PUT | `/api/docs/:id/pages/:n` | `{md}` → `OcrPage` (the page's markdown replaced by the reader's edit; done pages only) |
| DELETE | `/api/docs/:id/pages/:n/edit` | → `OcrPage` (the page's own OCR again) |
| POST | `/api/docs/:id/run` | `{pages: number[], again?: bool}` → 204 (drops those pages' edits; `again` reads done pages again, see below) |
| POST | `/api/docs/:id/focus` | `{page, preview?: bool}` → 204 |
| POST | `/api/docs/:id/stop` | → 204 |
| GET | `/api/docs/:id/events` | SSE stream of `OcrEvent` JSON (`event: ocr`): `state` once on connect, then live |
| GET | `/api/figures/:key/:settings/:name` | → PNG (name must be `figN.png`); `ETag` + `no-cache`, 304 on a matching `If-None-Match` (a page read again replaces its figures) |
| POST | `/api/docs/:id/save` | `{folder?: string, onlyDone: bool, mode?: "replace" \| "new", pages?: [from, to]}` → `{path, openUrl, unchanged}` |

Types:
- `Doc = {id, name, pages, done, running: bool, failed, job?, addedAt}` (`done` = cached
  pages; `failed` = pages its current job couldn't do, 0 once the job is gone;
  `job` = `{done, total}`, the running job's pages done of all it was asked
  for, only while it runs)
- `OcrPage = {page, md, figBase, ms, truncated, boxes, edited}` — `boxes` =
  `{line, end, box: [x1,y1,x2,y2]}[]`: the lines of `md` (0-based, end excluded)
  each grounding block became and its box out of 1000 of the page (none for an
  edited page or one cached before boxes were kept); `md` references figures as
  `![alt](figN.png)`; the UI resolves them against `figBase`
  (`/api/figures/<key>/<settings>/`).
- `OcrEvent` (tag `kind`): `state {total, done[], pending[], running[], failed: [page,msg][]}`,
  `warming`, `started {page}`, `tokens {page, text}`, `pageDone {page: OcrPage}`,
  `pageFailed {page, message}`, `finished`.

Save writes `<folder>/<name>.md` (numbered `name 2.md` if taken, never
overwrites); figures to `<folder>/.attachments/<name>/p<N>-fig<K>.png`
(numbered, never overwrites), embedded as standard markdown
`![alt](.attachments/<name>/p<N>-fig<K>.png)` (URL-encoded spaces). Pages in
order, a blank line apart, with no page marks (Harry's ask, 2026-10-20: Orchid
showed the old `<!-- page N -->` lines; Copy all markdown follows suit). Front matter:
only
`link: [<name>.pdf](.pdf/<name>.pdf)`, the PDF beside the note. `onlyDone:false` with
missing pages → 409 `{kind:"incomplete"}`; the UI then offers "Convert N
more" (run remaining, save when `finished`) or "Save done pages". Edited pages
are saved as edited.

Reading again: a run with `again` skips the cache for those of its pages
that are cached (the rest are read as any run reads them), sends
each with `temperature` 0.2 and `top_p` 0.9 (`AGAIN_TEMPERATURE`; every first
reading is at 0, so a plain Run of a done page always gives the same text),
and caches the new reading over the old one (`Cache::put_over`), which stays
until then. The UI offers it on a done page's head (Read again) for
the engines that support sampling. MinerU is deterministic.

A part: `pages: [from, to]` saves only those pages, as `<name> p<from>–<to>.md`
(`<name> p<N>.md` for one page), with its own record in `saves.json`
(keyed `<id>@<from>-<to>`), so it never replaces the whole document's note;
missing pages are counted within the part. The UI sends it when the Pages
choice is a range.

Each save pairs the note with the full original PDF in `.pdf/` beside it.
For example, `Books/Tour.md` uses `Books/.pdf/Tour.pdf`, including when the
title came from the opening heading. Optional source links point to that copy.
New notes skip names taken by a different PDF. Replacing a note leaves a
conflicting PDF untouched and reports an error.

Saving again: the last save of each document is kept in
`<data>/saves.json` (note path, hash of what was written, figure files). With
no `mode`, if that note still exists in the target folder: the same text →
restore the PDF if missing and leave the note alone, `unchanged: true`; otherwise 409 `saved` (the note is as it
was written) or `savedEdited` (changed since, e.g. in Obsidian), `message` the
note's file name. The UI then asks "Replace <note>?" / "Save as new".
`replace` writes over that note (temp file, then rename) and its figures,
removing only figure files it wrote before and no longer uses; `new` is the
numbered, never-overwrite save. `openUrl` is `orchid://open?path=…` (the note's
absolute path, percent-encoded): Orchid opens the vault holding the note (or its
folder) and the note. Every save (also one with nothing to write) opens the
note in Orchid at once: the server runs `open` (macOS) or `xdg-open` (Linux) on `openUrl` (not with
the fake model, whose notes are throwaway); the "Saved." toast opens it again.

## Reader UI — Proofreader

- A 222px left sidebar holds the Aster flower and wordmark, Reader and
  Benchmark links, the Reader's document queue and Add PDF.
- The workspace splits evenly between Original PDF and Markdown. The PDF
  fits the available space on a warm grey desk. Its zoom buttons adjust
  the scale in 25% steps. The Markdown pane scrolls independently and uses
  serif text, system headings and soft plum display equations. Edit opens
  the raw Markdown. Done editing and Cancel editing replace Edit.
- Pointing at a block rings its box on the PDF. Clicking the PDF scrolls
  the Markdown to the matching block. Streaming text hides raw OCR labels
  and boxes, page numbers and figure descriptions.
- The top toolbar shows the filename, page turner (click the count to type
  a page number), model, page scope, Export and Run. Export opens the Export
  tab of Document tools. Connection failures show a cloud icon with the
  reason in its tooltip. A timer shows how long the server has been warming.
  - **Model** switches engines immediately. Each option describes where
    the model runs. **Pages** selects the current page, a range, all
    pages (default), or pages to redo. Redo moves to the first failed or
    truncated page. Range keeps its field open so Enter can run the selection.
    **Run** is a filled plum button. Stop appears beside it
    while a job runs.
    Show a 3px toolbar meter of pages done in a soft plum, with a sweep
    while warming or generating, and a muted note only while
    something is under way (`Starting the server`, or `3 of 9 pages · about
    2 min left`).
- Below the panes, show the page number, time, any failure or truncation
  warning, and available page actions. These include Read again, Back to
  the OCR, Copy this page, Copy all markdown,
  and Save to Orchid (or Save to the chosen folder).
- The sidebar lists documents with their state and progress. Add PDF sits
  below the list. Dropping a PDF anywhere also adds it. Put converting
  documents first, show failed page counts and display Stop and Delete on
  hover or keyboard focus. Confirm deletion in the app. Up and Down move
  between rows.
- A block of the markdown double-clicked opens the page's raw markdown
  (monospace) as an editor with the caret at that block; Done (or turning
  the page, or ⌘↩) keeps it, Cancel or Escape leaves it (asking if changed);
  running an edited page asks first. ⌘S saves (an edit under way is kept
  first); ⌘↩ runs. With the Pages choice on a range, Save saves just those
  pages as a note of their own. The tab's title shows a converting
  document's `done/total`. ← / →, the arrows, the page field or
  a wheel gesture over the PDF turn the page and send `focus`; a pinch (or
  Ctrl + wheel) zooms the PDF up to 5×, which then scrolls; a double-click
  fits it again. A page with nothing yet shows one plum-worded "Convert this
  page" ("Try again" when it failed) on the markdown side. Without a
  connection (or a refused key) the Connect form stands in for the markdown.
  The document open last, and each document's page, open again (this
  browser's storage).
- Toasts sit bottom right, 16px in. An error's dot is red, the rest plum.
- While a job runs, its counts are its own (Pages 41–100 reads `12/60` in the
  tab's title and the Documents card, not `52/518`), and the title's tooltip
  adds about how long it has left once a few pages have come.
- At 960px and below, the sidebar becomes a header with a horizontally
  scrolling document list. At 700px and below, the Markdown pane stacks
  below the PDF and the workspace scrolls vertically.
- With no documents, show one Add PDF target in the workspace.
- Model selection stays in the toolbar. The Connect form appears in
  the Markdown pane for unread pages when disconnected. The output
  folder stays as set in `settings.json`.
- Keep the workspace light regardless of system theme. Use the system UI
  font for controls and a serif for the wordmark and notes. Use in-app
  dialogs, plain icon buttons, and dropdowns with a check by the selected
  item. Saved and error toasts appear at bottom right for three seconds.

## Testing

- Rust: the carried-over unit tests keep passing; API tests (axum + `tower`
  `oneshot`) with the shared fake OCR server; `ASTER_REAL=1` real 3-page
  test (manual).
- UI: vitest for state logic; one Playwright smoke test against the real
  binary with the fake OCR server (`ASTER_FAKE=1` env makes the server use
  an in-process fake model).
- Models: `models/test_adapter.py` (pytest, run by `uv` with only the adapter's
  dependencies) tests `models/adapter.py` with a fake model stream and
  FastAPI's test client: loop cut-off, retry, request parsing, blocks, auth,
  health and the streamed reply. `models/test_mineru_server.py` covers
  MinerU's block-to-grounding conversion. Rust unit tests in
  `src/ocr/datalab.rs` and `src/ocr/xiaomi.rs` cover
  their parsers and formatting.
- Gates: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, the
  model server tests, `npm run check`, `npm test`, `npx playwright
  test` — one `sh check.sh`.

## Benchmark tab

Open `/#benchmark` to compare each model’s raw Markdown against the same
PDF page. The saved textbook review comes from `GET /api/benchmark` (the
local `benchmark/report.json` in Aster’s data folder, or null). It stays
separate from the Reader library and persists independently of PDF removal.
The report contains extracted text. Keep it outside the repository.
Run `python3 scripts/score_textbooks.py` to reproduce the December review
scores from this file without calling a model.

The controlled study is stored in `benchmark/v2` under the Aster data folder.
`GET /api/benchmark/study` returns the samples, trials and grades. `GET /api/benchmark/source` serves the exercise PDF. Leaderboard
aggregates the applicable dimensions per trial, then averages trials.
Compare shows a word diff and the original page. Failures lists flagged
readings in ascending score order. Reviewers can override a flag without
altering the measured score. Dataset supports manual reference Markdown,
titles and categories. Edited references, review decisions, weights and
one custom dataset are stored in the browser’s IndexedDB. Removing the
original document does not remove results or review text.

New run accepts comma-separated page ranges up to 20 distinct pages from
a Reader document or all 150 controlled pages. The browser sends
`POST /api/docs/{id}/benchmark` with `{engine, pages}` for one or three
passes per selected connection. The reserved id `study` selects the
controlled PDF. Each pass gets a fresh queue and temporary cache, uses the
normal first-read pipeline, and times out after 15 minutes. The successful
OcrPage array includes Markdown, timings, truncation and block boxes.
Headers `x-warmup-ms` and `x-retries` carry the initial health-check time
and Aster retry count. Figures expire with the temporary cache.
`POST /api/benchmark/grade` takes an array of sample and reading pairs.
It invokes the project-local Python environment and returns metrics and
issues. The reader and viewing saved results do not require Python.
See [benchmark setup and scoring](../benchmark/README.md).

### Published benchmark

Benchmark opens the single **Paper + textbook** leaderboard at
`/#benchmark`. Older study links open this same view. Both study and source endpoints accept
`?published=true` to read from the fixed `benchmark/published` directory.
A separate read-only view compares runs, source checks and successive
Markdown pages, with export by document. The source manifest, scoring and
reproduction steps are in [benchmark setup](../benchmark/README.md).

## Document tools · 17 December 2026

Chandra is marked as the quality recommendation. Press ⌘F or Ctrl+F outside the editor to open Document tools on the Find tab.

- Find searches converted Markdown, including unloaded pages. Each matching page has a snippet that jumps to that page.
- Check compares converted pages with embedded PDF text, font sizes, code positions and Markdown structure. Findings are review hints. Scans without text get structural checks only.
- Compare shows word differences for the current page. Reading an alternative leaves the original cache intact. Accepting it changes the reading for this document and current base model. Re-select the base reading to undo. Manual edits must be reverted before accepting a different reading.
- Region sends only the selected crop for OCR, with a separate cache key. Copy the result into a note or the editor. The page is unchanged.
- While the current page is queued or converting before visible OCR text arrives, the Markdown pane shows a centered waiting status (`Starting the server…`, `Queued…`, or `Converting page N…`) and switches immediately to live rendered Markdown on the first visible token.
- Find loads saved readings independently so switching tools does not wait on search. Late search responses are discarded when the dialog closes or changes tabs.
- Convert uses one model for the entire unread selection. Quality selects Chandra and Fast selects Surya. The selected model is visible before conversion. Convert submits the visible page first through the same persistent queue as Run. The model is stored with the job. Stop cancels the remaining work. Closing the tab does not stop the job. Existing per-page choices remain accessible.
- Export suggests chapter starts from PDF bookmarks, then Markdown headings. Adjust the page numbers and titles before exporting one note or separate chapters. Only complete documents can use this export. Each code join requires approval. When lines match the PDF, monospaced positions supply indentation. Otherwise the editor previews a suggested offset. Changes affect export only. The ordinary Save workflow remains separate.

POST /api/docs/{id}/alternative accepts page, engine and optional region [left, top, right, bottom] in thousandths. GET /api/docs/{id}/choices lists overrides. PUT accepts page, engine and base. Overrides are stored in choices/{id}-{settings}.json and select the page's original cache entry, figures and timing. Save accepts optional chapter and joins keyed by the page before a break. Browser-local timing history groups completed standard runs by model and length (10–39, 40–159 and 160+ pages). Estimates exclude startup.

## Library and reader preferences · 17 December 2026

- Library → Batch shows unread pages and an estimated session price. Select PDFs and start now or choose a future local time. Aster records the timestamp and model with each queued job. The browser may close. The server must be running with that model selected and connected. Overdue jobs resume when eligible. Stop cancels an individual document. Submission skips edits and completed pages.
- Library → Cache reports logical bytes of recognized OCR files. Confirming cleanup rescans the page keys of every library PDF and removes only unused readings, crops and figures. Shared pages survive. Folders containing unexpected files are skipped.
- Library → My references stores verified Markdown for individual PDF pages in named sets in this browser. Score cached readings compares each engine's original text against those pages locally. Coverage comes first in the ranking, then quality. Removed PDFs contribute no readings.
- In large books the reader starts with one adjacent page on either side. Two consecutive steps in one direction extend the window to three ahead and one behind. A jump resets the window. Go to page can hold one additional cached destination while the number is being typed. Submitting reuses the read. Cancelling releases the extra page. Only Enter commits a typed jump. Completed Markdown renders immediately and streaming updates remain throttled. Prefetch only loads existing readings and PDF data.
- Document tools → Export supports plain Markdown, study notes and browser-local custom templates. Include `{{content}}` exactly once. Optional tokens are `{{title}}`, `{{source}}`, `{{model}}`, `{{pages}}` and `{{metadata}}`. The server accepts up to 16 KiB, applies the template after relinking figures and leaves the ordinary Save format unchanged.

See [local P2 measurements](notes/2026-12-17-p2.md) and [navigation benchmarks](notes/2026-12-17-navigation.md).


## Review, page versions and local conversion

- The open document checks new readings and the displayed page against PDF.js text and layout. Option + Right Arrow steps through known findings. Document tools → Check scans converted pages, displays unread, checked and flagged pages, and can filter to review only. A warning can be a formatting difference. An unflagged page can still contain errors.
- From Check, a deliberate retry sends only eligible flagged pages to the selected alternate engine. Edited pages and those already using that engine are excluded. Before accepting an alternative, the reader verifies that the original Markdown is unchanged, the page has no edit and the candidate is nonblank, untruncated and has fewer warnings. Stop ends scheduling. A request already sent may still be billed.
- PDF text offers a local text preview for likely prose. The user must choose to keep it. Tables, mathematical notation, code and figure captions are grounds to skip the shortcut. Figures and layout can still be lost. PUT `/api/docs/{id}/text/{page}` takes `{md}` on an unread page and stores it separately from model results and user edits. Existing OCR takes precedence. Normal conversion skips extracted pages.
- History reads `GET /api/docs/{id}/history/{page}`. Prior Markdown, source and snapshot time are stored in `versions/{id}/{page}.json` before replacement. Restore creates an edit and keeps the replaced version. Figure binaries are outside the history. Like edits, these records remain on disk when removing a PDF.
- Export offers individual paragraph joins, repeated header and footer removal, and local PDF links. The optional save fields are `continuations` (page numbers before breaks), `cleanup` and `sourceLinks`. Cleanup checks short edge lines present on at least two thirds of a section of three or more pages. Source links expose the local library path and depend on the PDF staying there. None of these options rewrites the saved readings.
- Library → Batch can disable prewarming on import. GET and PUT `/api/prewarm` report the effective setting and whether the environment has locked it. `ASTER_PREWARM=0` always disables it.

See the [full local comparison](notes/2026-12-17-complete/README.md).

## Page review and performance checks

Check uses the relative heights and left margins of PDF text to find likely subheadings that have disappeared or been flattened. It looks for missing captioned images, fewer steps in multiline equations, changed numeric table cells, merged headers and mismatched column counts. On scans with no text layer it checks Markdown structure, including numbered titles and likely pseudocode outside fences. These are prompts for a reader to inspect the source. They do not establish that a transcription is correct.

PDF text scans up to four unread pages at a time on demand. Opening Find or Convert does not scan the PDF for model selection. Personal reference scoring reads up to four cached pages concurrently. The evaluator loads equation rendering, image comparison and HTML parsing dependencies only for the pages that need them.

The build includes only the PDF viewer exports the app consumes. The KaTeX transform stores shared glyph metrics once. Run `node web/scripts/metrics.mjs` after a KaTeX upgrade to verify every dimension. The local suite checks archived page detections against the [previously missed readings](notes/2026-12-17-quality/previous-misses.csv) after running the checker. Neither reference labels nor known page IDs are inputs to the app's checker. See the [local results](notes/2026-12-17-quality/README.md).
