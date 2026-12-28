"""Shared Modal web adapter for the ONNX OCR pipelines."""

import asyncio
import base64
import binascii
from concurrent.futures import ProcessPoolExecutor
import json
import multiprocessing
from pathlib import Path
import subprocess
import tempfile

from adapter import image_data, serve

ENGINE = None
OCR = None


def init_worker(engine):
    global ENGINE, OCR
    ENGINE = engine
    if engine == "indra":
        import cv2
        import indra_ocr

        cv2.setNumThreads(2)
        OCR = indra_ocr.load(threads=2, math=True).ocr


def ocria_page(png):
    from liteparse._liteparse import run_cli

    with tempfile.TemporaryDirectory() as temp:
        image = Path(temp) / "page.png"
        output = Path(temp) / "page.json"
        image.write_bytes(png)
        try:
            run_cli([
                "lit", "parse", str(image), "--format", "json", "--extract-blocks",
                "--ocr-backend", "ocria-nano", "--num-workers", "1", "--quiet", "-o", str(output),
            ])
        except SystemExit as error:
            if error.code not in (None, 0):
                raise RuntimeError(f"LiteParse exited with {error.code}") from error
        return output.read_bytes()


def indra_page(png):
    import cv2
    import numpy as np

    gray = cv2.imdecode(np.frombuffer(png, np.uint8), cv2.IMREAD_GRAYSCALE)
    if gray is None:
        raise ValueError("the image could not be decoded")
    page = OCR(gray, turn=False)
    return json.dumps({
        "width": gray.shape[1],
        "height": gray.shape[0],
        "blocks": page.blocks,
        "markdown": page.markdown or "",
        "text": page.text or "",
    }).encode()


def read_page(png):
    raw = ocria_page(png) if ENGINE == "ocria" else indra_page(png)
    result = subprocess.run(
        ["/root/aster-proxy", "--ground", ENGINE],
        input=raw, capture_output=True, check=True, timeout=15,
    )
    return json.loads(result.stdout), False


def parse(body):
    try:
        return base64.b64decode(image_data(body), validate=True)
    except binascii.Error as error:
        raise ValueError("the image is not valid base64") from error


def app(model, engine, pages):
    pool = ProcessPoolExecutor(
        max_workers=pages,
        mp_context=multiprocessing.get_context("spawn"),
        initializer=init_worker,
        initargs=(engine,),
    )

    # Start the first worker while the client is rendering and uploading.
    pool.submit(bool)

    async def ready():
        return True

    async def read(png):
        return await asyncio.get_running_loop().run_in_executor(pool, read_page, png)

    return serve(model, ready, parse, read)
