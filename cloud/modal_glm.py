"""GLM-OCR whole-page OCR. Deploy with sh cloud/deploy.sh glm."""

import modal

import modal_vllm

MODEL = "zai-org/GLM-OCR"
MODEL_REVISION = "2e85a62840ccac27daa451df36c736c4636b8628"
PAGES = 16

image = modal_vllm.image(env=modal_vllm.SNAPSHOT_ENV)
app = modal.App("orchid-ocr-glm")
compile_cache = modal_vllm.cache("orchid-ocr-glm-cache")


@app.function(**modal_vllm.downloader(image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION)


@modal_vllm.snapshot_server(app, image, gpu=modal_vllm.A10G_OR_L4, pages=PAGES, cache=compile_cache)
class Glm:
    @modal.enter(snap=True)
    def load(self):
        self.vllm = modal_vllm.vllm(
            modal_vllm.model_dir(MODEL, MODEL_REVISION), MODEL,
            "--max-model-len", "16384",
            "--max-num-seqs", str(PAGES),
            "--max-num-batched-tokens", "8192",
            "--gpu-memory-utilization", "0.75",
            "--mm-processor-cache-gb", "0",
            "--limit-mm-per-prompt", '{"image": {"count": 1, "width": 2048, "height": 2048}}',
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
