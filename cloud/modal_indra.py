"""Indra OCR 1.2.0 with math recognition, on Modal CPU."""

import modal

from modal_cpu_ocr import image, web

MODEL = "datalab-to/indra-ocr"
PAGES = 4

app = modal.App("orchid-ocr-indra")


@web(app, PAGES, image(
    "indra-ocr==1.2.0",
    "python -c 'from indra_ocr import model_dir; model_dir(math=True)'",
))
def serve():
    from cpu_ocr import app

    return app(MODEL, "indra", PAGES)
