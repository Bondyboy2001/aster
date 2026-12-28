"""Unlimited-OCR-2 (baidu/Unlimited-OCR-2) on Modal: Baidu's customized SGLang
server behind `adapter.py`'s zero-buffering streaming proxy (all prompt,
layout-block parsing, loop detection and retry logic runs natively in Aster's
Rust client, `src/ocr/unlimited.rs`, giving live token streaming and zero PIL
decode on Modal).

Deploy with `sh cloud/deploy.sh unlimited` (it writes the app's `unlimited.json`).
Endpoints, all behind `Authorization: Bearer <key>` (the `orchid-ocr` Secret):

    POST <url>/v1/chat/completions   (one page image, `stream: true`)
    GET  <url>/v1/models

`GET <url>/health` is open and answers once SGLang has loaded the model.
One GPU, scale to zero after 30 seconds idle, weights and compile cache in Volumes.
"""

import json
import os
import subprocess
import threading
import time
from pathlib import Path

import modal

MODEL = "baidu/Unlimited-OCR-2"
MODEL_REVISION = "cb16b920ec2249c4b280f3aa67942e00b5099122"
# Files the app doesn't need, left out of the download; the offline lookup
# at start-up must leave them out too, or it finds the snapshot incomplete.
SKIP = ["assets/*", "*.pdf", "wheel/*"]
# Baidu's SGLang image, with its Unlimited-OCR-2 support.
SGLANG_IMAGE = (
    "lmsysorg/sglang:v0.5.20"
    "@sha256:06e4f2ed21afde4ff513cda65070124e727ba23ccaeff7712b8c40e1097d611f"
)
# The model's own repository ships the customized SGLang wheel its README
# recommends (vLLM has no Unlimited-OCR-2 support).
SGLANG_WHEEL = (
    f"https://huggingface.co/{MODEL}/resolve/{MODEL_REVISION}"
    "/wheel/sglang-0.5.20.dev13%2Bg75b9b06b02-py3-none-any.whl"
)
PORT = 8000
SGLANG_PORT = 8080

# The L4 was unavailable three times on 2026-10-30, and the A10G is faster;
# Modal takes the first type free.
GPU = ["A10G", "L4"]
# Pages read at once (Modal inputs, beside /health and /v1/models), which is
# also the requests SGLang batches.
PAGES = 16

here = Path(__file__).parent
image = (
    modal.Image.from_registry(SGLANG_IMAGE)
    .entrypoint([])
    # Modal looks for `python`; the image has only `python3`.
    .run_commands(
        "command -v python >/dev/null 2>&1 || ln -sf $(command -v python3) /usr/local/bin/python",
        f"pip install --no-cache-dir --no-deps --force-reinstall '{SGLANG_WHEEL}'"
        " && pip install --no-cache-dir fastokens==0.3.2 addict==2.4.0 easydict==1.13",
    )
    .env(
        {
            # The Volumes, not mounted over the image's own caches.
            "HF_HOME": "/weights",
            "TRITON_CACHE_DIR": "/sglang-cache/triton",
            "FLASHINFER_WORKSPACE_BASE": "/sglang-cache/flashinfer",
            # Unlimited-OCR-2's serving knobs, from Baidu's SGLang recipe.
            "SGLANG_UOCR_EANABLE_DOC_LIMIT": "1",
            "SGLANG_UOCR_DOC_GUNDAM_PAGE_WINDOW": "10",
            "SGLANG_UOCR_DOC_BASE_PAGE_WINDOW": "10",
            "SGLANG_UOCR_MAX_PAGE_TOKENS": "20000",
            "SGLANG_OPT_UOCR_SAM_REL_POS_BIAS_MB": "64",
            "SGLANG_UOCR_SHM_WRAP_MODEL_DATA": "1",
            "SGLANG_UOCR_SHM_WRAP_MIN_MB": "1",
            "SGLANG_VLM_CACHE_SIZE_MB": "0",
            "PYTORCH_CUDA_ALLOC_CONF": "expandable_segments:True",
        }
    )
    .add_local_file(here / "proxy/aster-proxy", "/root/aster-proxy")
)

weights = modal.Volume.from_name("orchid-ocr-weights", create_if_missing=True)
compile_cache = modal.Volume.from_name("orchid-ocr-unlimited-cache", create_if_missing=True)

app = modal.App("orchid-ocr-unlimited")


@app.function(image=image, volumes={"/weights": weights}, timeout=1800)
def download():
    """Fetch the weights into the Volume on a CPU container, so GPU cold starts never download."""
    from huggingface_hub import snapshot_download

    snapshot_download(MODEL, revision=MODEL_REVISION, ignore_patterns=SKIP)
    # Once all the weights are in, deploy.sh skips this step.
    marker = Path("/weights/orchid-done", MODEL_REVISION)
    marker.parent.mkdir(exist_ok=True)
    marker.touch()
    weights.commit()


@app.function(
    image=image,
    gpu=GPU,
    scaledown_window=30,
    max_containers=2,
    timeout=900,
    secrets=[modal.Secret.from_name("orchid-ocr")],
    volumes={"/weights": weights, "/sglang-cache": compile_cache},
)
# 4 inputs over the pages, so /health and /v1/models never queue behind them.
@modal.concurrent(max_inputs=PAGES + 4, target_inputs=PAGES)
@modal.web_server(PORT, startup_timeout=900)
def serve():
    from huggingface_hub import snapshot_download

    model = snapshot_download(
        MODEL, revision=MODEL_REVISION, ignore_patterns=SKIP, local_files_only=True
    )
    env = {**os.environ, "HF_HUB_OFFLINE": "1"}
    # Full prefill and decode graphs, as Baidu's SGLang recipe serves it.
    cuda_graph_cfg = json.dumps(
        {"prefill": {"backend": "full", "full_prefill_max_req": PAGES}}
    )
    sglang = subprocess.Popen(
        [
            "python3",
            "-m",
            "sglang.launch_server",
            "--model-path",
            model,
            "--served-model-name",
            MODEL,
            "--chat-template",
            "unlimited-ocr",
            "--tokenizer-backend",
            "fastokens",
            "--tokenizer-worker-num",
            "4",
            "--context-length",
            "16384",
            "--mem-fraction-static",
            "0.7",
            "--max-running-requests",
            str(PAGES),
            "--max-prefill-tokens",
            "2048",
            "--enable-custom-logit-processor",
            "--enable-streaming-session",
            "--allow-auto-truncate",
            "--disable-radix-cache",
            "--mm-preprocess-cache-size-mb",
            "0",
            "--cuda-graph-backend-decode",
            "full",
            "--cuda-graph-max-bs-decode",
            str(PAGES),
            "--cuda-graph-backend-prefill",
            "full",
            "--cuda-graph-max-bs-prefill",
            "16384",
            "--cuda-graph-bs-prefill",
            "1024",
            "2048",
            "--cuda-graph-config",
            cuda_graph_cfg,
            "--host",
            "127.0.0.1",
            "--port",
            str(SGLANG_PORT),
            "--log-level",
            "warning",
        ],
        env=env,
    )
    # The proxy starts at once and answers /health with 503 until SGLang
    # does; the app waits on /health.
    extra = {"skip_special_tokens": False, "images_config": {"crop_mode": True}}
    try:
        from sglang.srt.sampling.custom_logit_processor import (
            DeepseekOCRNoRepeatNGramLogitProcessor,
        )

        extra["custom_logit_processor"] = DeepseekOCRNoRepeatNGramLogitProcessor.to_str()
        extra["custom_params"] = {
            "ngram_size": 35,
            "window_size": 128,
            "page_token_id": 128827,
            "eos_token_id": 1,
            "max_page_tokens": 8192,
        }
    except Exception:
        pass
    server = subprocess.Popen(
        ["/root/aster-proxy", MODEL],
        cwd="/root",
        env={
            **env,
            "PORT": str(PORT),
            "VLLM_URL": f"http://127.0.0.1:{SGLANG_PORT}/v1",
            "PROXY_EXTRA_BODY_JSON": json.dumps(extra),
        },
    )

    # If either dies, take the container down with it instead of idling on a GPU.
    def watchdog(name, proc):
        code = proc.wait()
        print(f"{name} exited with code {code}; stopping the container", flush=True)
        os._exit(1)

    # Once the model answers, save the compile caches written during start-up.
    def commit_cache_when_ready():
        import urllib.request

        while sglang.poll() is None:
            try:
                urllib.request.urlopen(
                    f"http://127.0.0.1:{SGLANG_PORT}/v1/models", timeout=5
                )
                compile_cache.commit()
                return
            except Exception:
                time.sleep(2)

    for name, proc in (("sglang", sglang), ("proxy", server)):
        threading.Thread(target=watchdog, args=(name, proc), daemon=True).start()
    threading.Thread(target=commit_cache_when_ready, daemon=True).start()
