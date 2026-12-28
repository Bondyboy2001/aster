"""OCRia-nano 1.5.2 with LiteParse, on Modal CPU."""

import modal

from modal_cpu_ocr import image, web

MODEL = "llamaindex/OCRia-nano"
PAGES = 4

app = modal.App("orchid-ocr-ocria")


@web(app, PAGES, image("liteparse==2.26.0", "lit models pull ocria-nano@1.5.2"))
def serve():
    from cpu_ocr import app

    return app(MODEL, "ocria", PAGES)
