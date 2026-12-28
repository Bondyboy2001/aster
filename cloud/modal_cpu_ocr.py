"""Modal image and container settings for Aster's CPU OCR endpoints."""

from pathlib import Path

import modal

HERE = Path(__file__).parent


def image(package, download):
    return (
        modal.Image.debian_slim(python_version="3.12")
        .apt_install("libgomp1", "libgl1", "libglib2.0-0")
        .pip_install(package, "fastapi", "httpx", "uvicorn")
        .env({
            "XDG_CACHE_HOME": "/root/.cache",
            "HF_HOME": "/root/.cache/huggingface",
            "ORT_INTRA_OP_NUM_THREADS": "2",
            "OMP_NUM_THREADS": "2",
            "OPENBLAS_NUM_THREADS": "1",
        })
        .run_commands(download)
        .add_local_file(HERE / "proxy/aster-proxy", "/root/aster-proxy")
        .add_local_python_source("adapter", "cpu_ocr", "modal_cpu_ocr")
    )


def web(app, pages, image):
    def decorate(serve):
        return app.function(
            image=image,
            cpu=pages * 2,
            memory=4096,
            scaledown_window=30,
            max_containers=1,
            timeout=600,
            secrets=[modal.Secret.from_name("orchid-ocr")],
        )(modal.concurrent(max_inputs=pages + 2)(modal.asgi_app()(serve)))

    return decorate
