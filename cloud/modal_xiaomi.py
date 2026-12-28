"""Xiaomi-OCR-0 (xiaomi-research/Xiaomi-OCR-0) on Modal: vLLM behind
`adapter.py`'s zero-buffering streaming proxy (all prompt, OTSL-to-HTML,
loop detection and retry logic runs natively in Aster's Rust client,
`src/ocr/xiaomi.rs`, giving live token streaming and zero PIL decode on Modal).

Deploy with `sh cloud/deploy.sh xiaomi` (it writes the app's `xiaomi.json`).
Endpoints, all behind `Authorization: Bearer <key>` (the `orchid-ocr` Secret):

    POST <url>/v1/chat/completions   (one page image, `stream: true`)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once vLLM has loaded the model.
A10G, scale to zero after 30 seconds idle, up to 2 containers, weights and
compile cache in Volumes; vLLM is kept in a GPU memory snapshot, so a cold
start takes seconds.
"""

import modal

import modal_vllm

MODEL = "xiaomi-research/Xiaomi-OCR-0"
MODEL_REVISION = "bbd8cf8d21f256b3644b44cb860f3a7cecb93c30"
# Files the app doesn't need, left out of the download.
SKIP = ["assets/*", "example_pics/*", ".eval_results/*"]
# Pin A10G so GPU snapshots always hit the same GPU type.
GPU = "A10G"
# Pages read at once (Modal inputs, beside /health and /v1/models), which is
# also the sequences vLLM batches.
PAGES = 32

image = modal_vllm.image(env=modal_vllm.SNAPSHOT_ENV)
app = modal.App("orchid-ocr-xiaomi")
compile_cache = modal_vllm.cache("orchid-ocr-xiaomi-cache")


@app.function(**modal_vllm.downloader(image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION, SKIP)


@modal_vllm.snapshot_server(app, image, gpu=GPU, pages=PAGES, cache=compile_cache)
class Xiaomi:
    @modal.enter(snap=True)
    def load(self):
        # The context Xiaomi's README serves it with; a page is at most 2048 px a
        # side (about 4100 image tokens), leaving room for the 8192-token reply.
        self.vllm = modal_vllm.vllm(
            modal_vllm.model_dir(MODEL, MODEL_REVISION, SKIP),
            MODEL,
            "--max-model-len", "16384",
            "--max-num-seqs", str(PAGES),
            "--max-cudagraph-capture-size", str(PAGES),
            "--max-num-batched-tokens", "8192",
            "--gpu-memory-utilization", "0.85",
            "--mm-processor-cache-gb", "0",
            "--limit-mm-per-prompt", '{"image": {"count": 1, "width": 2048, "height": 2048}}',
            "--enable-prefix-caching",
            "--enable-sleep-mode",
        )
        self.proxy = modal_vllm.adapter(["/root/aster-proxy", MODEL])
        modal_vllm.sleep(self.vllm, compile_cache, MODEL)

    @modal.enter(snap=False)
    def wake(self):
        modal_vllm.wake(self.vllm, ("proxy", self.proxy))

    @modal.web_server(modal_vllm.PORT, startup_timeout=900)
    def serve(self):
        pass
