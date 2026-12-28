"""Ephemeral one-GPU Chandra benchmark. No production endpoint changes."""

import os
import secrets
import subprocess
from pathlib import Path

import modal
import modal_datalab
import modal_vllm
from modal_chandra import MODEL, MODEL_REVISION, SKIP

token = secrets.token_hex(32)
sequences = int(os.environ.get("TUNE_SEQS", "16"))
tokens = int(os.environ.get("TUNE_TOKENS", "2048"))
app = modal.App(f"aster-chandra-tune-{sequences}-{tokens}")
params = {
    "TUNE_SEQS": str(sequences),
    "TUNE_TOKENS": str(tokens),
    "ORCHID_OCR_KEY": token,
}


@app.function(
    image=modal_datalab.snapshot_image.add_local_python_source("modal_chandra"),
    gpu="A10G",
    volumes={"/weights": modal_vllm.weights},
    secrets=[modal.Secret.from_dict(params)],
    max_containers=1,
    scaledown_window=30,
    timeout=900,
)
@modal.concurrent(max_inputs=sequences + 4)
@modal.web_server(modal_vllm.PORT, startup_timeout=600)
def serve():
    seq = int(os.environ["TUNE_SEQS"])
    budget = os.environ["TUNE_TOKENS"]
    print("Benchmark", seq, budget, flush=True)
    vllm, proxy = modal_datalab.launch(
        MODEL,
        MODEL_REVISION,
        SKIP,
        seq,
        "--max-model-len",
        "18000",
        "--max-num-batched-tokens",
        budget,
        "--enable-sleep-mode",
    )
    modal_vllm.guard(vllm, ("proxy", proxy))
    modal_vllm.wait_for(vllm)


@app.local_entrypoint()
def main():
    root = Path(__file__).resolve().parents[1]
    subprocess.run(
        [
            root / "benchmark/.venv/bin/python",
            root / "benchmark/tune.py",
            str(sequences),
            str(tokens),
        ],
        input=token,
        text=True,
        env={**os.environ, "TUNE_URL": serve.get_web_url()},
        check=True,
        timeout=1250,
    )
