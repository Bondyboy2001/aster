"""Surya OCR 2.5 (datalab-to/surya-ocr-2.5) on Modal: vLLM behind
`adapter.py`'s zero-buffering streaming proxy (all prompt, compact-HTML
decoding, merged-cell normalization, Markdown conversion, loop detection
and retry logic runs natively in Aster's Rust client, `src/ocr/datalab.rs`).
The rest is `modal_datalab.py` and `modal_vllm.py`.

Deploy with `sh cloud/deploy.sh surya` (it writes the app's `surya.json`).
Endpoints, all behind `Authorization: Bearer <key>` (the `orchid-ocr` Secret):

    POST <url>/v1/chat/completions   (one page image, `stream: true`)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once vLLM has loaded the model.
One GPU, scale to zero after 30 seconds idle, weights and compile cache in Volumes;
vLLM is kept in a GPU memory snapshot, so a cold start takes seconds.
"""

import modal

import modal_datalab
import modal_vllm

MODEL = "datalab-to/surya-ocr-2.5"
MODEL_REVISION = "4b3f4752bd4d40680afdf756f8fced3b3b55e714"
# Files the app doesn't need, left out of the download.
SKIP = ["static/*"]
# Pin A10G so GPU snapshots always hit the same GPU type.
GPU = "A10G"
# Pages read at once (Modal inputs, beside /health and /v1/models), which is
# also the sequences vLLM batches: Surya's own setting for a 24 GB GPU.
PAGES = 32

app = modal.App("orchid-ocr-surya")
compile_cache = modal_vllm.cache("orchid-ocr-surya-cache")


@app.function(**modal_vllm.downloader(modal_datalab.image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION, SKIP)


@modal_vllm.snapshot_server(app, modal_datalab.snapshot_image, gpu=GPU, pages=PAGES, cache=compile_cache)
class Surya:
    @modal.enter(snap=True)
    def load(self):
        # Surya's own vLLM settings (`surya.inference.backends.vllm`) for a 24
        # GB GPU; the checkpoint has no MTP head, so no speculative decoding.
        self.vllm, self.proxy = modal_datalab.launch(
            MODEL, MODEL_REVISION, SKIP, PAGES,
            "--max-model-len", "24576",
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
