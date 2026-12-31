#!/usr/bin/env python3
"""An OCR model on this computer: `ocr-local.py <engine>`, the engine being a key of `models/pins.json`.

The systemd user services `aster-<engine>-server` run this (see setup-ocr-local.sh); each is started by its first
request and stopped when nothing has asked for a while. Everything listens on 127.0.0.1.
Each is vLLM alone, but for MinerU, which has a server of ours in front (`models/mineru_server.py`); if one of the two
processes ends, so does the other.
"""

import fcntl
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
HOME = Path(os.environ.get("ASTER_LOCAL") or Path.home() / ".local/share/aster-local")
HUB = Path(os.environ.get("HF_HOME") or Path.home() / ".cache/huggingface") / "hub"
ENGINE = sys.argv[1]
ENGINES = json.loads((ROOT / "models/pins.json").read_text())
PINS = ENGINES[ENGINE]
# Aster's requests are passed to the port after the engine's own.
PORT = PINS["PORT"] + 1
# Where the model itself listens, when something is in front of it.
BEHIND = {"mineru": 8214}
# GiB of graphics memory that must be free before it starts. On 16 GB Chandra runs alone, and the
# others can share it when there is room. Xiaomi checks Chandra's equations once Chandra has read the pages.
NEEDS = {"surya": 6.5, "chandra": 11.2, "xiaomi": 7.5, "mineru": 9.5}[ENGINE]


def model_port(engine):
    return BEHIND.get(engine, ENGINES[engine]["PORT"] + 1)


def weights(prefix):
    """The folder of the revision `models/pins.json` names, which setup downloaded."""
    path = HUB / f"models--{PINS[prefix].replace('/', '--')}" / "snapshots" / PINS[f"{prefix}_REVISION"]
    if not path.is_dir():
        sys.exit(f"{path} is missing; run sh scripts/setup-ocr-local.sh {ENGINE}")
    return str(path)


def free():
    query = ["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"]
    return int(subprocess.run(query, capture_output=True, text=True, check=True).stdout.split()[0]) / 1024


COUNTS = r"^vllm:num_requests_(?:running|waiting)\{.*\} (\S+)$"


def idle(engine):
    """Whether that model is loaded and has no page to read."""
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{model_port(engine)}/metrics", timeout=5) as r:
            counts = re.findall(COUNTS, r.read().decode(), re.MULTILINE)
        return bool(counts) and not any(map(float, counts))
    except OSError:
        return False


def make_room():
    """Wait until the graphics card has room: a model at work finishes first, one idle for 10 seconds is stopped."""
    quiet = dict.fromkeys(ENGINES.keys() - {ENGINE}, 0)
    if free() < NEEDS:
        print(f"{ENGINE} is waiting for {NEEDS} GB of free graphics memory", flush=True)
    while free() < NEEDS:
        for engine in quiet:
            quiet[engine] = quiet[engine] + 1 if idle(engine) else 0
            if quiet[engine] == 10:
                print(f"Stopping {engine}, which is idle", flush=True)
                subprocess.run(["systemctl", "--user", "stop", f"aster-{engine}.service"], check=False)
        time.sleep(1)


key = (HOME / "key").read_text().strip()
env = {
    **os.environ,
    "HF_HUB_OFFLINE": "1",
    "VLLM_NO_USAGE_STATS": "1",
    "PYTHONDONTWRITEBYTECODE": "1",
}
IMAGE = ["--limit-mm-per-prompt", '{"image": {"count": 1, "width": 2048, "height": 2048}}']
PIXELS = ["--mm-processor-kwargs", '{"min_pixels": 3136, "max_pixels": 6291456}']


def own(venv):
    """What a process of that environment needs. Its compiled kernels are its own: they name the environment's files, so
    two sharing a cache would each compile them again after the other."""
    cache = {} if venv == "vllm" else {"FLASHINFER_WORKSPACE_BASE": f"{HOME}/kernels/{venv}"}
    return {"PATH": f"{HOME}/{venv}/bin:{env['PATH']}", **cache}


def vllm(gib, seqs, context, batch, *args, name=None, venv="vllm"):
    """vLLM with a KV cache of `gib` GiB, reading `seqs` pages (or regions) at once."""
    command = [
        f"{HOME}/{venv}/bin/vllm", "serve", weights("MODEL"),
        "--host", "127.0.0.1", "--port", str(model_port(ENGINE)),
        "--served-model-name", name or PINS["MODEL"],
        "--dtype", "bfloat16",
        "--mm-processor-cache-gb", "0",
        # The KV cache is a fixed size, so a model starts the same whatever else is on the graphics card. The
        # share is only what must be free at the start (0.92 unless told).
        "--kv-cache-memory-bytes", str(int(gib * 2**30)),
        "--gpu-memory-utilization", "0.2",
        # Measures memory only, which the fixed size makes needless: 2 to 6 s off the start.
        "--skip-mm-profiling",
        "--max-num-seqs", str(seqs),
        "--max-model-len", str(context),
        "--max-num-batched-tokens", str(batch),
        "--uvicorn-log-level", "warning",
        *args,
    ]
    # Asked by Aster itself, it needs the key; behind another server, that does.
    lock = {} if ENGINE in BEHIND else {"VLLM_API_KEY": key}
    return command, {**env, **own(venv), **lock}


def front(module, venv, **settings):
    """One of `models/`'s servers, in front of the model."""
    code = f"""
import sys, uvicorn
sys.path.insert(0, {str(ROOT / "models")!r})
{module}
uvicorn.run(app, host="127.0.0.1", port={PORT}, log_level="warning")
"""
    model = f"http://127.0.0.1:{model_port(ENGINE)}/v1"
    return [f"{HOME}/{venv}/bin/python", "-c", code], {**env, "ORCHID_OCR_KEY": key, "VLLM_URL": model, **settings}


# Measured on an RTX 5080, which each keeps 97 to 99% busy.
# Surya's KV cache of 2 GiB filled up; 3 GiB read 7% more pages. Xiaomi's of 1 GiB did too: 3 GiB and 32 pages at
# once instead of 16 read 28% more, and 6 GiB no more than that. MinerU reads a page in about ten parts, so 32 pages
# need room for more than 64: 128 read 8% more. Bigger token budgets, a recorded image encoder
# (`cudagraph_mm_encoder`) and, for Surya and Chandra, vLLM 0.36 gained 3% at most.
# Chandra is made FP8 as it loads, in 3 GB less than the original. On olmOCR-bench's old maths scans (three runs each) a
# scale per channel passed 88.2% of the checks, one per tensor 87.1% and the original 88.5%, which took 1.4 times as
# long. fp8_per_block doesn't run on an RTX 5080. The KV cache is
# what limits it: 2 GiB read 56 pages a minute, 3 GiB 67, 4 GiB 75, 5 GiB 78. Speculative decoding (its MTP head) was no
# faster and spoiled the text.
if ENGINE == "surya":
    commands = [vllm(3, 32, 24576, 8192, "--max-cudagraph-capture-size", "32", "--enable-prefix-caching", *IMAGE, *PIXELS)]
elif ENGINE == "chandra":
    commands = [vllm(4, 32, 18000, 4096, "--quantization", "fp8_per_channel", "--no-enable-prefix-caching", *IMAGE, *PIXELS)]
elif ENGINE == "xiaomi":
    commands = [vllm(3, 32, 16384, 8192, "--max-cudagraph-capture-size", "32", "--no-enable-prefix-caching", *IMAGE)]
else:
    commands = [
        vllm(
            2, 128, 8192, 16384, "--no-enable-prefix-caching",
            "--logits-processors", "mineru_vl_utils:MinerULogitsProcessor", name="mineru", venv="vllm36",
        ),
        front("from mineru_server import app", "vllm36", MINERU_SERVED_MODEL="mineru"),
    ]

signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
# One model loads at a time, so each sees how much the others really take.
loading = open(HOME / "loading.lock", "w")
fcntl.flock(loading, fcntl.LOCK_EX)
make_room()
running = [subprocess.Popen(command, env=e) for command, e in commands]


def alive():
    return all(p.poll() is None for p in running)


def health():
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health", timeout=5) as r:
            return r.status
    except urllib.error.HTTPError as e:
        return e.code
    except OSError:
        return None


try:
    # Requests wait in the socket until something here answers.
    while alive() and not health():
        time.sleep(0.1)
    if alive() and "NOTIFY_SOCKET" in os.environ:
        subprocess.run(["systemd-notify", "--ready"], check=False)
    # Those in front say 503 until the model has loaded.
    while alive() and health() != 200:
        time.sleep(0.5)
    loading.close()
    while alive():
        time.sleep(1)
    sys.exit(f"{ENGINE} stopped: exit codes {[p.poll() for p in running]}")
finally:
    for p in running:
        p.terminate()
    for p in running:
        try:
            p.wait(timeout=10)
        except subprocess.TimeoutExpired:
            p.kill()
