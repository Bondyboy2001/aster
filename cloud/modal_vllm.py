"""What the Modal apps that run a model behind vLLM with an adapter beside it
share (`modal_oxr.py`, `modal_surya.py`, `modal_chandra.py`,
`modal_xiaomi.py`; LightOnOCR's `modal_ocr.py` is vLLM alone and keeps its
own): the vLLM image, the weights Volume, the weights download, the `serve`
function's settings, and starting and watching the servers in the container.

Each app is one GPU, a 30-second idle window, weights and its
compile cache in Volumes; `/health` is open and the rest is behind the
`orchid-ocr` Secret's key (the adapter checks it).
"""

import base64
import io
import json
import os
import subprocess
import threading
import time
import urllib.request
from pathlib import Path

import modal

HERE = Path(__file__).parent
# The vLLM image Surya's own client runs its model in (`VLLM_DOCKER_IMAGE`),
# which OXR's Dockerfile also builds on; Chandra and Xiaomi use it for the
# same architecture (Qwen3.5).
VLLM_IMAGE = (
    "vllm/vllm-openai:v0.25.1"
    "@sha256:e4f88a835143cd22aee2397a26ec6bb80b3a4a6fe0c882bcbc63822904766089"
)
IDLE_SECONDS = 30
# The adapter's port (the app's endpoint) and vLLM's, inside the container.
PORT = 8000
VLLM_PORT = 8080
VLLM_URL = f"http://127.0.0.1:{VLLM_PORT}/v1"
# The L4 was unavailable three times on 2026-10-30, and the A10G is faster;
# Modal takes the first type free.
A10G_OR_L4 = ["A10G", "L4"]

# A snapshotted vLLM's environment: its sleep endpoints, and one compile
# thread, which Modal's snapshots need.
SNAPSHOT_ENV = {"VLLM_SERVER_DEV_MODE": "1", "TORCHINDUCTOR_COMPILE_THREADS": "1"}

weights = modal.Volume.from_name("orchid-ocr-weights", create_if_missing=True)


def image(*commands, env=None, files=(), modules=()):
    """The vLLM image with `commands` run over it and `env` set, and in
    /root: the adapter (`adapter.py`), `files` (beside it in cloud/), this
    module and `modules`."""
    built = (
        modal.Image.from_registry(VLLM_IMAGE)
        .entrypoint([])
        # Modal looks for `python`; the image has only `python3`.
        .run_commands("ln -sf $(command -v python3) /usr/local/bin/python", *commands)
        .env(
            {
                # The Volumes, not mounted over the image's own caches.
                "HF_HOME": "/weights",
                "VLLM_CACHE_ROOT": "/vllm-cache",
                "TRITON_CACHE_DIR": "/vllm-cache/triton",
                **(env or {}),
            }
        )
    )
    for name in ("adapter.py", *files):
        built = built.add_local_file(HERE / name, f"/root/{name}")
    built = built.add_local_file(HERE / "proxy/aster-proxy", "/root/aster-proxy")
    return built.add_local_python_source("modal_vllm", *modules)


def cache(name):
    """The app's compile cache Volume."""
    return modal.Volume.from_name(name, create_if_missing=True)


def downloader(image):
    """`download`'s settings: a CPU container with the weights Volume."""
    return {"image": image, "volumes": {"/weights": weights}, "timeout": 1800}


def download(model, revision, skip=None):
    """Fetch the weights into the Volume on a CPU container, so GPU cold
    starts never download. `skip` leaves out files the app doesn't need."""
    from huggingface_hub import snapshot_download

    snapshot_download(model, revision=revision, ignore_patterns=skip)
    # Once all the weights are in, deploy.sh skips this step.
    marker = Path("/weights/orchid-done", revision)
    marker.parent.mkdir(exist_ok=True)
    marker.touch()
    weights.commit()


def server(app, image, *, gpu, pages, cache, max_containers=2):
    """`serve`'s decorator: the web server on `gpu`, `pages` pages at once."""

    def decorate(serve):
        serve = modal.web_server(PORT, startup_timeout=900)(serve)
        # 4 inputs over the pages, so /health and /v1/models never queue
        # behind them.
        serve = modal.concurrent(max_inputs=pages + 4, target_inputs=pages)(serve)
        return app.function(
            image=image,
            gpu=gpu,
            scaledown_window=IDLE_SECONDS,
            max_containers=max_containers,
            timeout=900,
            secrets=[modal.Secret.from_name("orchid-ocr")],
            volumes={"/weights": weights, "/vllm-cache": cache},
        )(serve)

    return decorate


def snapshot_server(app, image, *, gpu, pages, cache, max_containers=2, idle_seconds=IDLE_SECONDS, target_inputs=None, max_inputs=None):
    """`server` for a class whose vLLM is loaded once and kept in a GPU memory
    snapshot: a cold start restores it in seconds instead of starting vLLM
    (about 100 s). The class starts its servers in `@modal.enter(snap=True)`
    and ends with `sleep`, then calls `wake` in `@modal.enter(snap=False)`;
    its `serve` method is the `modal.web_server`. The first cold starts after
    a deploy (and on each GPU type) make the snapshot, and are slower."""

    def decorate(cls):
        cls = modal.concurrent(max_inputs=max_inputs or pages + 4, target_inputs=target_inputs or pages)(cls)
        return app.cls(
            image=image,
            gpu=gpu,
            scaledown_window=idle_seconds,
            max_containers=max_containers,
            timeout=900,
            secrets=[modal.Secret.from_name("orchid-ocr")],
            volumes={"/weights": weights, "/vllm-cache": cache},
            enable_memory_snapshot=True,
            experimental_options={"enable_gpu_snapshot": True},
        )(cls)

    return decorate


def model_dir(model, revision, skip=None):
    """The weights' folder in the Volume (the same `skip` as `download`'s, or
    the lookup finds the snapshot incomplete)."""
    from huggingface_hub import snapshot_download

    return snapshot_download(model, revision=revision, ignore_patterns=skip, local_files_only=True)


def offline():
    """The servers' environment: the weights are in the Volume already."""
    return {**os.environ, "HF_HUB_OFFLINE": "1"}


def vllm(model, served, *args):
    """vLLM serving the weights at `model` as `served` on VLLM_PORT, with
    `args`."""
    return subprocess.Popen(
        [
            "vllm", "serve", model,
            "--served-model-name", served,
            "--host", "127.0.0.1",
            "--port", str(VLLM_PORT),
            "--dtype", "bfloat16",
            *args,
            "--uvicorn-log-level", "warning",
        ],
        env=offline(),
    )


def adapter(command, cwd=None, **env):
    """The adapter on PORT, told where vLLM is (`VLLM_URL`). It starts at once
    and answers /health with 503 until the model does; the app waits on
    /health."""
    env = {**offline(), "PORT": str(PORT), "VLLM_URL": VLLM_URL, **env}
    return subprocess.Popen(command, cwd=cwd, env=env)


def _cache_fingerprint(root="/vllm-cache"):
    """Count and latest mtime of files in `root` so warm boots skip redundant
    Volume commits when nothing new was compiled."""
    count, latest = 0, 0
    for dirpath, _, filenames in os.walk(root):
        count += len(filenames)
        for name in filenames:
            try:
                mt = os.stat(os.path.join(dirpath, name)).st_mtime_ns
                if mt > latest:
                    latest = mt
            except OSError:
                pass
    return count, latest


def watch(cache, vllm, *others):
    """If vLLM or any of the `others` ((name, process) pairs) dies, take the
    container down with it instead of idling on a GPU; once vLLM answers, save
    the compile caches written during start-up to `cache` if changed."""
    before = _cache_fingerprint()

    def commit_cache_when_ready():
        while vllm.poll() is None:
            try:
                urllib.request.urlopen(f"{VLLM_URL}/models", timeout=5)
                if _cache_fingerprint() != before:
                    cache.commit()
                return
            except Exception:
                time.sleep(2)

    guard(vllm, *others)
    threading.Thread(target=commit_cache_when_ready, daemon=True).start()


def guard(vllm, *others):
    """Take the container down if vLLM or any of the `others` ((name,
    process) pairs) dies, instead of idling on a GPU."""

    def watchdog(name, proc):
        code = proc.wait()
        print(f"{name} exited with code {code}; stopping the container", flush=True)
        os._exit(1)

    for name, proc in (("vllm", vllm), *others):
        threading.Thread(target=watchdog, args=(name, proc), daemon=True).start()


def post(path, body=None):
    """POST `body` (JSON) to vLLM's `path`."""
    request = urllib.request.Request(
        f"http://127.0.0.1:{VLLM_PORT}{path}",
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    return urllib.request.urlopen(request, timeout=600).read()


def wait_for(vllm):
    """Until vLLM answers; an error if it exits first."""
    while vllm.poll() is None:
        try:
            urllib.request.urlopen(f"{VLLM_URL}/models", timeout=5)
            return
        except Exception:
            time.sleep(1)
    raise RuntimeError(f"vLLM exited with code {vllm.returncode}")


def sleep(vllm, cache, served):
    """Before the snapshot: once vLLM (started with `--enable-sleep-mode`)
    answers, read one page to compile the image path, persist the resulting
    caches, then put it to sleep (weights to CPU memory, KV
    cache freed), as Modal's vLLM example does."""
    from PIL import Image, ImageDraw

    wait_for(vllm)
    page = Image.new("RGB", (1583, 2048), "white")
    ImageDraw.Draw(page).text((100, 100), "A warm-up page.", fill="black")
    buf = io.BytesIO()
    page.save(buf, format="PNG")
    url = "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode()
    post("/v1/chat/completions", {
        "model": served,
        "messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": url}},
            {"type": "text", "text": "Read this page."},
        ]}],
        "max_tokens": 64,
        "temperature": 0,
    })
    cache.commit()
    post("/reset_prefix_cache")
    post("/sleep?level=1")


def wake(vllm, *others):
    """After a restore: wake vLLM, wait until it answers, and watch it and
    the `others` ((name, process) pairs)."""
    post("/wake_up")
    wait_for(vllm)
    guard(vllm, *others)
