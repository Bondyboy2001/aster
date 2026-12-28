"""What Surya's and Chandra's Modal apps (`modal_surya.py`,
`modal_chandra.py`) share: the vLLM image and starting vLLM behind
`adapter.py --proxy` in the container."""

import modal_vllm

image = modal_vllm.image(modules=["modal_datalab"])
# The same for a snapshotted app (`modal_vllm.snapshot_server`).
snapshot_image = modal_vllm.image(
    env=modal_vllm.SNAPSHOT_ENV, modules=["modal_datalab"]
)


def launch(model, revision, skip, pages, *vllm_args):
    """`start`'s two servers, unwatched: (vLLM, the proxy)."""
    vllm = modal_vllm.vllm(
        modal_vllm.model_dir(model, revision, skip),
        model,
        "--max-num-seqs", str(pages),
        "--max-cudagraph-capture-size", str(pages),
        "--gpu-memory-utilization", "0.85",
        "--enable-prefix-caching",
        "--mm-processor-cache-gb", "0",
        "--limit-mm-per-prompt", '{"image": {"count": 1, "width": 2048, "height": 2048}}',
        "--mm-processor-kwargs", '{"min_pixels": 3136, "max_pixels": 6291456}',
        *vllm_args,
    )
    proxy = modal_vllm.adapter(["/root/aster-proxy", model])
    return vllm, proxy
