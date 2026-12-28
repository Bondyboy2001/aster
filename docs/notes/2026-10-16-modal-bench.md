# Modal LightOnOCR-3-4B benchmark (2026-10-16)

Server: `cloud/modal_ocr.py`, vLLM 0.30.0 + transformers 5.16.1 (LightOn's tested pins),
one L4 (24 GB), `max_containers=1`, `@modal.concurrent(max_inputs=16)` (since raised to 20 for
headroom), `--max-num-seqs 16`, `--max-model-len 16384`, scale to zero after 300 s idle. The
endpoint URL is only in `ocr.json` (written by `cloud/deploy.sh`), not in the repo.

Fixture: `cloud/fixtures/maths-3p.pdf` (arXiv paper; p1 algorithm + maths, p2 three figures +
formulas, p3 two tables). Pages rendered with pypdfium2, `draw_annots=False`, longest side
2048 px (1583 × 2048), PNG 685–862 KiB. Every page is 3,152 prompt tokens.

## Results

| Measure | Value |
|---|---|
| Cold start, scaled-to-zero → first token (first boot ever, compiling) | 272 s (health ready 269 s + TTFT 2.6 s) |
| Cold start, scaled-to-zero → first token (compile cache warm) | **140 s** (health ready 138 s + TTFT 2.5 s) |
| First-token latency, warm, N=1 | 2.6 s |
| First-token latency, warm, N=4 / 8 / 16 (mean) | 9.2 s / 6.9 s / 11.0 s |
| Decode speed, one stream | 27–28 tokens/s |
| Warm s/page, N=1, grounding (p1 / p2 / p3) | 103 s / 71 s / 116 s (2,838 / 1,933 / 3,193 tokens) |
| Warm s/page, N=1, plain (p1) | 59 s (1,599 tokens) |
| Pages/min, N=1 (p2+p3, grounding) | 0.64 (27 tok/s) |
| Pages/min, N=4 (p1,p2,p3,p1) | 1.78 (80 tok/s) |
| Pages/min, N=8 (p1–p3 cycled) | 3.31 (142 tok/s) |
| Pages/min, N=16 (p1–p3 cycled) | 5.50 (244 tok/s) * |
| GPU-s/page at N=1 / 4 / 8 / 16 | 93 / 34 / 18 / 11 |
| $/100 pages, L4 only ($0.000222/s) at N=1 / 4 / 8 / 16 | $2.07 / $0.75 / $0.40 / $0.24 |
| $/100 pages incl. CPU + RAM (est. +15 %) at N=16 | ≈ $0.28 |
| Fixed cost per session: cold start + 300 s idle tail | ≈ 440 s ≈ $0.10–0.12 |

\* Another session sent 3 requests to the same server while the N=16 run was going, so 5.5
pages/min is a lower bound.

Throughput still rises almost linearly with concurrency at 16: decode is memory-bound and
batching is nearly free until the KV cache fills (319,722 tokens of KV cache after the 2048-px profiling change ≈ 50 pages of
3.2k prompt + 3.2k output). Per-page latency grows only mildly (mean 93 s at N=1 → 150 s at N=16).

### max_side

Kept at **2048** (model card and LightOn's client: the Qwen3.5-based 4B was trained at 2048 and
the server takes the image as sent). The 1540 comparison was dropped to save time.

### Plain vs grounding (page 1)

- Text is the same apart from formatting: plain renders the algorithm title as `# Algorithm 3`
  and keeps the loop nesting as indentation with `**for**`; grounding flattens nested list
  items into separate `![list]` blocks and once escaped the dollars (`\$BCEWithLogitsLoss()\$`,
  LightOn's client repairs `\$x\$` → `$x$`; do the same in post-processing).
- Grounding costs more tokens: 2,838 vs 1,599 on page 1 (+77 %, many short list blocks each
  with a box), far above the model card's +25 % average. Pages of prose cost less extra.
- Figures get boxes only with grounding.

### Figure label

Page 2's three figure panels come back as **`image`**, with a one-line description as the
content, e.g. `![image](87,77,493,162) Quantum circuit diagram with angle embedding and
RY/RX gates across four qubit lines.` Sub-figure letters are separate `caption` blocks.
Charts with data would be `chart` (content is an HTML table). Labels seen across the three
pages: `title`, `text`, `text+`, `list`, `formula`, `caption`, `image`, `table`,
`page_number`. Full list (model card): `text`, `title`, `list`, `header`, `footer`,
`page_number`, `footnote`, `caption`, `formula`, `code`, `table`, `image`, `chart`,
`header_image`, `footer_image`, `aside_text`, plus a `+` suffix for continuation blocks.

## Chosen settings

- `max_side`: **2048**
- prompt: **`"grounding"`** (figure boxes are needed for crops; text quality equal to plain)
- `N` (pages in flight): **16**, matching vLLM's cap (`--max-num-seqs 16`; Modal `max_inputs=20`
  leaves 4 slots for `/health` and `/v1/models`).
  Of 1/4/8/16, only 16 reaches 90 % of the best throughput. The focus page should still be
  sent first.
- `max_tokens`: **6144** (largest page seen: 3,193 tokens; the context fits 16,384 − 3,152).
- sampling: `temperature` 0.2, `top_p` 1.0 (LightOn client defaults for the 4B),
  `chat_template_kwargs: {"enable_thinking": false}`.
- Baseline throughput: **5.5 pages/min** at N=16 (0.64 at N=1).

## Request body that worked

`POST <url>/v1/chat/completions`, headers `Authorization: Bearer <key>`,
`Content-Type: application/json`:

```json
{
  "model": "lightonai/LightOnOCR-3-4B",
  "messages": [
    {
      "role": "user",
      "content": [
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,<PNG, longest side 2048>"}},
        {"type": "text", "text": "grounding"}
      ]
    }
  ],
  "max_tokens": 6144,
  "temperature": 0.2,
  "top_p": 1.0,
  "stream": true,
  "stream_options": {"include_usage": true},
  "chat_template_kwargs": {"enable_thinking": false}
}
```

For plain transcription, leave out the text part (image only). The response is OpenAI SSE:
`data: {"choices":[{"delta":{"content":"…"}}]}` lines, a final chunk with `usage`, then
`data: [DONE]`. `finish_reason` was `stop` on every page.

## Client notes (for the Rust client)

- **Warm up with `GET <url>/health`** (no auth) and follow redirects until it returns 200.
  Modal answers any request that has had no response after 150 s with a **303** to a
  `__modal_function_call_id` URL. A POST sent to a cold server got that 303 after ~5 min; when
  the client then gave up, Modal cancelled the input and **killed the starting container**. GET
  redirects are safe to follow. Send page POSTs only after `/health` is 200.
- Cancelling a streaming request on a warm server is safe: the container keeps running.
- `GET /v1/models` without the key → 401; with it → `["lightonai/LightOnOCR-3-4B"]`.
- Upload is ~0.7–0.9 MiB per page as PNG.

## Server notes

- `debian_slim` has no `nvcc`; vLLM's FlashInfer sampler JIT-compiles with it and the engine
  died on the first boot. Fixed with `VLLM_USE_FLASHINFER_SAMPLER=0`.
- The key is passed as `VLLM_API_KEY` (not `--api-key`) so it never appears in Modal logs.
- A watchdog exits the container if vLLM dies, so a broken boot doesn't sit on a GPU until
  `startup_timeout`.
- Weights are fetched into Volume `orchid-ocr-weights` by a CPU function (`download`) in
  `deploy.sh`; torch.compile and Triton caches live in Volume `orchid-ocr-vllm-cache` and are
  committed as soon as the server is healthy.
- First boot breakdown: engine init 212 s (profiling/warm-up run 95 s, torch.compile 35 s,
  CUDA graphs 13 s), plus image pull and weight load. With the caches warm, engine init is
  38 s (torch.compile 2.8 s loaded from the AOT cache, profiling 1.6 s); the other ~100 s of the
  140 s cold start is GPU scheduling, image load, Python imports and weight load.
- Scale to zero confirmed: last request ~15:50, `modal container list` empty at 15:56:29 (≈ 5–6 min idle), and the next request cold-started a new container.

## Options if it needs to be faster (not tested)

- Raise the cap to 32 in flight (`max_inputs`, `--max-num-seqs`); KV cache has room for ~50.
- A10G has twice the L4's memory bandwidth (600 vs 300 GB/s) at $0.000306/s; decode is
  bandwidth-bound, so it should be ~1.5–2× faster per page and cheaper per page.
- FP8 weights (`--quantization fp8`, supported on L4) roughly halve the bytes per token.

## Follow-up, 2026-10-17: GPU, FP8 and 32 in flight

Same fixture and request, grounding, 32 pages at once (p1–p3 cycled), `--max-num-seqs 32`,
`max_inputs=36`. Each variant ran as its own app with its own compile-cache Volume.

| Variant | First boot (compiling) | 32 pages | Pages/min | Tok/s | GPU $/100 pages |
|---|---|---|---|---|---|
| L4, bf16 | 357 s | 244 s | 7.9 | 347 | $0.17 |
| L4, FP8 (`--quantization fp8`) | 355 s | 198 s | 9.7 | 424 | $0.14 |
| **A10G, bf16** | **200 s** | **139 s** | **13.8** | **600** | **$0.13** |
| A10G, FP8 | fails to start: vLLM's FP8 CUTLASS kernel needs sm89+ (A10G is sm86) | | | | |

- 32 in flight beats 16 on the L4 too (7.9 vs 5.5 pages/min); KV cache still had room.
- Text and maths match the reference outputs as closely as a fresh L4 run does (temperature
  0.2): the only maths differences are inline vs display formatting and spacing, in every
  variant.
- L4 cold start with caches warm, at 32 sequences: 172 s.

**Chosen:** A10G, bf16, 32 in flight (server and client), scale to zero after 120 s idle
(was 300 s: the idle tail was most of a short session's cost).
- A10G cold start with caches warm, no snapshot: 195 s.

### GPU memory snapshots: tried, rolled back (2026-10-17)

`enable_memory_snapshot=True` + `experimental_options={"enable_gpu_snapshot": True}`, vLLM
started in `@modal.enter(snap=True)`, one warm-up request, `POST /sleep?level=1` (8.7 GiB of
weights to CPU), then `/wake_up` in `@modal.enter(snap=False)` (1.3 s).

- In a separate test app, cold starts restored from the snapshot in **9 s and 13 s** (vs 195 s);
  pages read the same as without it.
- On the live app, three cold starts in a row each **made a new snapshot** ("Snapshot created")
  instead of restoring one, so no gain (172–221 s, about the same as without). Probably the
  snapshot is tied to where the container lands.
- **Security:** sleep/wake need `VLLM_SERVER_DEV_MODE=1`, which also serves vLLM's development
  endpoints, and the API key only guards `/v1/…`, so they were open to anyone with the URL.
  Don't use this on the public endpoint as is. To try again: snapshot without sleep mode
  (GPU snapshot of the loaded model, no dev mode), or keep dev mode but put the server on an
  internal port behind a proxy that only passes `/v1` and `/health`.
