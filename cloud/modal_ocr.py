"""LightOnOCR-3-4B behind vLLM's OpenAI-compatible server, on Modal.

Deploy with `sh cloud/deploy.sh` (it creates the `orchid-ocr` Secret and writes
Aster's connection file). Endpoints, all behind `Authorization: Bearer <key>`:

    POST <url>/v1/chat/completions   (OpenAI format, `stream: true` supported)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once the model is loaded (used to warm up).
A10G, scale to zero after 30 seconds idle, up to 2 containers for long books,
weights and compile cache in Volumes; vLLM is kept in a GPU memory snapshot
behind `adapter.py`'s zero-buffering streaming proxy (keeping `/sleep` and
`/wake_up` private on loopback), so cold starts restore in seconds.
"""

import os
import subprocess
from pathlib import Path

import modal

import modal_vllm

MODEL = "lightonai/LightOnOCR-3-4B"
# Pinned by LightOn's client repo (github.com/lightonai/LightOnOCR, pyproject `vllm` extra):
# 0.30.0 is the version they test; 0.27.1 makes the models loop.
VLLM_VERSION = "0.30.0"
TRANSFORMERS_VERSION = "5.16.1"
PORT = modal_vllm.PORT
HERE = Path(__file__).parent

image = (
    modal.Image.debian_slim(python_version="3.12")
    .uv_pip_install(
        f"vllm=={VLLM_VERSION}",
        f"transformers=={TRANSFORMERS_VERSION}",
        "huggingface_hub==1.33.0",
        "httpx",
        "openai",
    )
    .env(
        {
            "HF_HOME": "/root/.cache/huggingface",
            "VLLM_CACHE_ROOT": "/root/.cache/vllm",
            # FlashInfer's sampler is JIT-compiled with nvcc, which debian_slim lacks.
            "VLLM_USE_FLASHINFER_SAMPLER": "0",
            # Keep Triton's compiled kernels with vLLM's compile cache, in the Volume.
            "TRITON_CACHE_DIR": "/root/.cache/vllm/triton",
            **modal_vllm.SNAPSHOT_ENV,
        }
    )
    .add_local_file(HERE / "proxy/aster-proxy", "/root/aster-proxy")
    .add_local_python_source("modal_vllm")
)

weights = modal.Volume.from_name("orchid-ocr-weights", create_if_missing=True)
compile_cache = modal.Volume.from_name("orchid-ocr-vllm-cache", create_if_missing=True)

app = modal.App("orchid-ocr")


@app.function(
    image=image,
    volumes={"/root/.cache/huggingface": weights},
    timeout=1800,
)
def download():
    """Fetch the weights into the Volume on a CPU container, so GPU cold starts never download."""
    from huggingface_hub import snapshot_download

    snapshot_download(MODEL)
    weights.commit()


@app.cls(
    image=image,
    gpu="A10G",
    scaledown_window=modal_vllm.IDLE_SECONDS,
    max_containers=2,
    timeout=900,
    secrets=[modal.Secret.from_name("orchid-ocr")],
    volumes={
        "/root/.cache/huggingface": weights,
        "/root/.cache/vllm": compile_cache,
    },
    enable_memory_snapshot=True,
    experimental_options={"enable_gpu_snapshot": True},
)
# 36 inputs over vLLM's 32 sequences, so /health and /v1/models never queue behind 32 pages.
@modal.concurrent(max_inputs=36, target_inputs=32)
class LightOn:
    @modal.enter(snap=True)
    def load(self):
        cmd = [
            "vllm",
            "serve",
            MODEL,
            "--host", "127.0.0.1",
            "--port", str(modal_vllm.VLLM_PORT),
            "--max-model-len", "16384",
            # One page image per request, at most 2048 px a side: also keeps vLLM's start-up
            # memory profiling to a 2048-px dummy image instead of the processor's maximum.
            "--limit-mm-per-prompt", '{"image": {"count": 1, "width": 2048, "height": 2048}}',
            # From the model card / LightOn's serve table for the 4B.
            "--default-chat-template-kwargs", '{"enable_thinking": false}',
            "--mm-processor-cache-gb", "0",
            "--no-enable-prefix-caching",
            "--max-num-seqs", "32",
            "--max-cudagraph-capture-size", "32",
            "--enable-sleep-mode",
            "--uvicorn-log-level", "warning",
        ]
        env = {**os.environ, "HF_HUB_OFFLINE": "1"}
        self.vllm = subprocess.Popen(cmd, env=env)
        self.proxy = modal_vllm.adapter(["/root/aster-proxy", MODEL])
        modal_vllm.sleep(self.vllm, compile_cache, MODEL)

    @modal.enter(snap=False)
    def wake(self):
        modal_vllm.wake(self.vllm, ("proxy", self.proxy))

    @modal.web_server(PORT, startup_timeout=900)
    def serve(self):
        pass
