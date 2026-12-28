"""Chandra OCR 2 (datalab-to/chandra-ocr-2) on Modal: vLLM behind
`adapter.py`'s zero-buffering streaming proxy (all prompt, HTML parsing,
Markdown conversion, loop detection and retry logic runs natively in Aster's
Rust client, `src/ocr/datalab.rs`). The rest is `modal_datalab.py` and
`modal_vllm.py`.

Deploy with `sh cloud/deploy.sh chandra` (it writes the app's `chandra.json`).
Endpoints, all behind `Authorization: Bearer <key>` (the `orchid-ocr` Secret):

    POST <url>/v1/chat/completions   (one page image, `stream: true`)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once vLLM has loaded the model.
A10G, scale to zero after 120 seconds idle, up to 4 containers, weights and
compile cache in Volumes; vLLM is kept in a GPU memory snapshot, so a cold
start takes seconds.
"""

import modal

import modal_datalab
import modal_vllm

MODEL = "datalab-to/chandra-ocr-2"
MODEL_REVISION = "9f4aae71e1d68e40f99af49362db6c8ad3c6d551"
# Files the app doesn't need, left out of the download.
SKIP = ["*.png"]
GPU = "A10G"
# Per A10G. See docs/notes/2026-12-13-chandra-vllm.md.
PAGES = 32
# A GPU is sent at most 20 requests (16 pages, and room for /health), so the
# first one to start doesn't take the pages the others were started for.

app = modal.App("orchid-ocr-chandra")
compile_cache = modal_vllm.cache("orchid-ocr-chandra-cache")


@app.function(**modal_vllm.downloader(modal_datalab.image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION, SKIP)


@modal_vllm.snapshot_server(app, modal_datalab.snapshot_image, gpu=GPU, pages=PAGES, cache=compile_cache, max_containers=4, idle_seconds=120, target_inputs=16, max_inputs=20)
class Chandra:
    @modal.enter(snap=True)
    def load(self):
        # Allow larger prefill batches without changing per-page limits.
        self.vllm, self.proxy = modal_datalab.launch(
            MODEL, MODEL_REVISION, SKIP, PAGES,
            "--max-model-len", "18000",
            "--max-num-batched-tokens", "8192",
            "--enable-sleep-mode",
        )
        modal_vllm.sleep(self.vllm, compile_cache, MODEL)

    @modal.enter(snap=False)
    def wake(self):
        modal_vllm.wake(self.vllm, ("proxy", self.proxy))

    @modal.web_server(modal_vllm.PORT, startup_timeout=900)
    def serve(self):
        pass
