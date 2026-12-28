"""PaddleOCR-VL-1.8 (`PaddlePaddle/PaddleOCR-VL-1.8`) on Modal: the 0.9B
VLM behind vLLM, and `paddle_server.py`, which runs `PaddleOCRVL`
(PP-DocLayoutV4 layout analysis on CPU + vLLM region recognition) and answers
like the LightOnOCR server (`modal_ocr.py`). The rest is `modal_vllm.py`.

Deploy with `sh cloud/deploy.sh paddle` (it writes the app's `paddle.json`).
Endpoints, all behind `Authorization: Bearer <key>` (the `orchid-ocr` Secret):

    POST <url>/v1/chat/completions   (one page image, `stream: true`)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once vLLM and the layout pipeline are
loaded. One GPU, scale to zero after 30 seconds idle, weights and compile cache
in Volumes.
"""

import modal

import modal_vllm

MODEL = "PaddlePaddle/PaddleOCR-VL-1.8"
MODEL_REVISION = "104b2c073daf3dd0fa96d2f1eca46c5002f0e6f5"
SERVED = "PaddleOCR-VL-1.8-0.9B"

GPU = modal_vllm.A10G_OR_L4
# Pages read at once (Modal inputs, beside /health and /v1/models).
PAGES = 16
# Region requests in flight to vLLM across those pages.
BLOCKS = 64

image = modal_vllm.image(
    "python3 -m venv /opt/paddle-venv"
    " && /opt/paddle-venv/bin/pip install --no-cache-dir"
    " --default-timeout=120 --retries=5"
    " --extra-index-url https://www.paddlepaddle.org.cn/packages/stable/cu126/"
    " paddlepaddle-gpu==3.3.1"
    " 'paddleocr[doc-parser]==3.8.0'"
    " fastapi httpx openai uvicorn",
    env={
        "PADDLE_PDX_CACHE_HOME": "/weights/paddlex",
        "PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK": "True",
        # Keep Paddle's allocator modest so it shares the GPU cleanly with vLLM.
        "FLAGS_fraction_of_gpu_memory_to_use": "0.15",
    },
    files=["paddle_server.py"],
)
app = modal.App("orchid-ocr-paddle")
compile_cache = modal_vllm.cache("orchid-ocr-paddle-cache")


@app.function(**modal_vllm.downloader(image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION)


@modal_vllm.server(app, image, gpu=GPU, pages=PAGES, cache=compile_cache)
def serve():
    model = modal_vllm.model_dir(MODEL, MODEL_REVISION)
    vllm = modal_vllm.vllm(
        model,
        SERVED,
        "--trust-remote-code",
        "--max-num-batched-tokens", "16384",
        "--no-enable-prefix-caching",
        "--mm-processor-cache-gb", "0",
        "--gpu-memory-utilization", "0.78",
        "--max-num-seqs", str(BLOCKS),
    )
    server = modal_vllm.adapter(
        ["/opt/paddle-venv/bin/python", "/root/paddle_server.py"],
        PADDLE_SERVED_MODEL=SERVED,
        PADDLE_MAX_CONCURRENCY=str(BLOCKS),
        HF_HUB_OFFLINE="0",
    )
    modal_vllm.watch(compile_cache, vllm, ("paddle_server", server))
