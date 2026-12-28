"""OXR (SoMarkAI/OXR-1.0) on Modal: the model behind vLLM, the D-FINE layout
model, and `oxr_server.py`, which reads each page with OXR's pipeline and
answers like the LightOnOCR server (`modal_ocr.py`). The rest is
`modal_vllm.py`.

Deploy with `sh cloud/deploy.sh oxr` (it writes the app's `oxr.json`).
Endpoints, all behind `Authorization: Bearer <key>` (the `orchid-ocr` Secret):

    POST <url>/v1/chat/completions   (one page image, `stream: true`)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once vLLM and D-FINE are loaded.
One GPU, scale to zero after 30 seconds idle, weights and compile cache in Volumes.
"""

import subprocess

import modal

import modal_vllm

MODEL = "SoMarkAI/OXR-1.0"
MODEL_REVISION = "5dee44e7086f92eb48b21889cd2fb8c4b663b94e"
# The OXR pipeline's code, at the commit this was built and measured on. Its
# runtime is its Dockerfile's base image, the vLLM image (vLLM 0.25.1, torch
# 2.11.0+cu130, transformers 5.13.1), which its vLLM plugin is pinned to.
OXR_COMMIT = "b2ee4ac12ed220bf7fefa74951babf0d3b05e766"
DFINE_PORT = 8081

GPU = modal_vllm.A10G_OR_L4
# Pages read at once (Modal inputs, beside /health and /v1/models).
PAGES = 16
# Block requests in flight to vLLM across those pages (OXR's semaphore), which
# is also the sequences vLLM batches.
BLOCKS = 64

image = modal_vllm.image(
    # The pipeline and the layout service, in their own environments over the
    # base's packages, as OXR's Dockerfile has them.
    f"curl -fsSL https://github.com/SoMarkAI/OXR/archive/{OXR_COMMIT}.tar.gz"
    " | tar -xz -C / && mv /OXR-* /app",
    "python3 -m venv --system-site-packages /opt/oxr-venv"
    " && /opt/oxr-venv/bin/pip install --no-cache-dir"
    " -c /app/docker/requirements.allinone.txt /app",
    "python3 -m venv --system-site-packages /opt/dfine-venv"
    " && /opt/dfine-venv/bin/pip install --no-cache-dir"
    " -r /app/services/layout_analyze/requirements.txt",
    # The model's vLLM plugin, from the model repository at its revision.
    "python3 -c \"from huggingface_hub import snapshot_download;"
    f" snapshot_download('{MODEL}', revision='{MODEL_REVISION}',"
    " allow_patterns=['plugins/*'], local_dir='/opt/oxr-model')\""
    " && pip install --no-cache-dir --no-deps --no-build-isolation"
    " /opt/oxr-model/plugins/vllm",
    env={"VLLM_PLUGINS": "oxr"},
    files=["oxr_server.py"],
)
app = modal.App("orchid-ocr-oxr")
compile_cache = modal_vllm.cache("orchid-ocr-oxr-cache")


@app.function(**modal_vllm.downloader(image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION)


@modal_vllm.server(app, image, gpu=GPU, pages=PAGES, cache=compile_cache)
def serve():
    model = modal_vllm.model_dir(MODEL, MODEL_REVISION)
    vllm = modal_vllm.vllm(
        model,
        "oxr",
        "--trust-remote-code",
        "--chat-template", f"{model}/chat_template.jinja",
        "--max-model-len", "16384",
        # From OXR's start script: the plugin's attention backend.
        "--attention-config", '{"backend":"TRITON_ATTN"}',
        # Room on the GPU for D-FINE.
        "--gpu-memory-utilization", "0.80",
        "--max-num-seqs", str(BLOCKS),
        "--max-cudagraph-capture-size", str(BLOCKS),
    )
    dfine = subprocess.Popen(
        [
            "/opt/dfine-venv/bin/python", "-m", "uvicorn", "dfine_la.api:app",
            "--app-dir", "/app/services/layout_analyze",
            "--host", "127.0.0.1",
            "--port", str(DFINE_PORT),
            "--log-level", "warning",
        ],
        env={
            **modal_vllm.offline(),
            "MODEL_PATH": f"{model}/layout_analysis/last.pth",
            "DFINE_DEVICE": "cuda",
            "DFINE_CUDA_GRAPH": "1",
            "DFINE_PARALLEL_PREPROCESS": "1",
        },
    )
    server = modal_vllm.adapter(
        ["/opt/oxr-venv/bin/python", "/root/oxr_server.py"],
        OXR__LAYOUT_ANALYZE_MODEL__URL=f"http://127.0.0.1:{DFINE_PORT}",
        OXR__OXR_MODEL__URL=modal_vllm.VLLM_URL,
        OXR__OXR_MODEL__MODEL_NAME="oxr",
        OXR__OXR_MODEL__MAX_CONCURRENCY=str(BLOCKS),
    )
    modal_vllm.watch(compile_cache, vllm, ("d-fine", dfine), ("oxr_server", server))
