"""PaddleOCR-VL-1.8 (`PaddlePaddle/PaddleOCR-VL-1.8`) behind the API in
`adapter.py`. It runs in the Paddle container on Modal (`modal_paddle.py`),
next to the vLLM server holding the model; `/health` answers once vLLM and
the PaddleOCRVL layout pipeline are ready.

Each page goes through PaddleOCR's `PaddleOCRVL` pipeline (PP-DocLayoutV4 layout
detection, reading order, and vLLM region recognition), and the reply is in
LightOnOCR's grounding format, one block per detected block in reading order:
`![label](x1,y1,x2,y2) markdown`, the box on a 0 to 1000 scale of the page
image. Pictures (`image`, `chart`, `seal`) are emitted as `![image](x1,y1,x2,y2)`
so the app crops them into figures. Page headers, footers, page numbers and
aside text are left out.
"""

import asyncio
import base64
import os
import re
import threading

import adapter

MODEL = "PaddlePaddle/PaddleOCR-VL-1.8"
SERVED = os.environ.get("PADDLE_SERVED_MODEL", "PaddleOCR-VL-1.8-0.9B")
MAX_CONCURRENCY = int(os.environ.get("PADDLE_MAX_CONCURRENCY", "64"))

LEFT_OUT = {"header", "header_image", "footer", "footer_image", "number", "aside_text"}
PICTURES = {"image", "chart", "seal"}
DOC_TITLES = {"doc_title"}
SUB_TITLES = {"paragraph_title", "abstract_title", "reference_title", "content_title"}
DISPLAY_FORMULAS = {"formula", "display_formula"}
INLINE_FORMULAS = {"inline_formula"}
CAPTIONS = {"table_title", "figure_title", "chart_title"}
FOOTNOTES = {"footnote", "vision_footnote"}
CODES = {"algorithm"}

_RE_DISPLAY_BRACKETS = re.compile(r"^\s*\\\[(.*)\\\]\s*$", re.DOTALL)

_pipeline = None
_pipeline_lock = threading.Lock()


def _field(item, attr, dict_key, default=None):
    if isinstance(item, dict):
        return item.get(dict_key, default)
    return getattr(item, attr, default)


def _heading(text, prefix):
    cleaned = " ".join(text.split())
    if cleaned.startswith("#"):
        return cleaned
    return f"{prefix} {cleaned}"


def _display_formula(text):
    stripped = text.strip()
    m = _RE_DISPLAY_BRACKETS.match(stripped)
    if m:
        inner = m.group(1).strip()
        return f"$$\n{inner}\n$$"
    if stripped.startswith("$$") and stripped.endswith("$$") and len(stripped) >= 4:
        return stripped
    return f"$$\n{stripped}\n$$"


def grounded(blocks, width, height):
    """Turn PaddleOCRVL `parsing_res_list` blocks into Aster grounding lines."""
    if width <= 0 or height <= 0:
        raise ValueError(f"invalid page size: {width}x{height}")
    out = []
    for item in blocks:
        label = _field(item, "label", "block_label", "text")
        if label in LEFT_OUT:
            continue
        bbox = _field(item, "bbox", "block_bbox")
        if not bbox or len(bbox) != 4:
            continue
        x1, y1, x2, y2 = bbox
        box = [
            1000.0 * (x1 / width),
            1000.0 * (y1 / height),
            1000.0 * (x2 / width),
            1000.0 * (y2 / height),
        ]
        if label in PICTURES:
            out.append(adapter.block("image", box))
            continue

        content = (_field(item, "content", "block_content", "") or "").strip()
        if not content:
            continue

        if label in DOC_TITLES:
            out.append(adapter.block("title", box, _heading(content, "#")))
        elif label in SUB_TITLES:
            out.append(adapter.block("title", box, _heading(content, "##")))
        elif label in DISPLAY_FORMULAS:
            out.append(adapter.block("formula", box, _display_formula(content)))
        elif label in INLINE_FORMULAS:
            out.append(adapter.block("formula", box, content))
        elif label == "table":
            out.append(adapter.block("table", box, content))
        elif label in CAPTIONS:
            out.append(adapter.block("caption", box, content))
        elif label in FOOTNOTES:
            out.append(adapter.block("footnote", box, content))
        elif label in CODES:
            out.append(adapter.block("code", box, content))
        else:
            out.append(adapter.block("text", box, content))
    return out


def _load_pipeline():
    global _pipeline
    if _pipeline is not None:
        return _pipeline
    with _pipeline_lock:
        if _pipeline is None:
            from paddleocr import PaddleOCRVL

            _pipeline = PaddleOCRVL(
                pipeline_version="v1.8",
                vl_rec_backend="vllm-server",
                vl_rec_server_url=adapter.VLLM,
                vl_rec_api_model_name=SERVED,
                vl_rec_max_concurrency=MAX_CONCURRENCY,
                use_doc_orientation_classify=False,
                use_doc_unwarping=False,
                use_layout_detection=True,
                use_chart_recognition=False,
                use_seal_recognition=False,
                device=os.environ.get("PADDLE_DEVICE", "gpu:0"),
            )
    return _pipeline


async def ready():
    await adapter.vllm_answers()
    await asyncio.to_thread(_load_pipeline)
    return True


def parse(body):
    import cv2
    import numpy as np

    data = adapter.image_data(body)
    image = cv2.imdecode(np.frombuffer(base64.b64decode(data), np.uint8), cv2.IMREAD_COLOR)
    if image is None:
        raise ValueError("the image can't be decoded")
    temperature = adapter.temperature(body)
    top_p = float(body.get("top_p") or 0.95) if temperature else None
    return image, temperature, top_p


def _predict(image, temperature, top_p):
    pipeline = _load_pipeline()
    kwargs = {}
    if temperature:
        kwargs["temperature"] = temperature
        kwargs["top_p"] = top_p
    results = list(pipeline.predict_iter(image, **kwargs))
    height, width = image.shape[:2]
    blocks = results[0]["parsing_res_list"] if results else []
    return grounded(blocks, width, height), False


async def read_page(parsed):
    image, temperature, top_p = parsed
    return await asyncio.to_thread(_predict, image, temperature, top_p)


app = adapter.serve(MODEL, ready, parse, read_page, loading="loading the models")

if __name__ == "__main__":
    adapter.run(app, "paddle")
