"""MinerU2.5-Pro (`opendatalab/MinerU2.5-Pro-2605-1.2B`) behind the API in
`adapter.py`, next to the vLLM server holding the model.

Its own client (`mineru-vl-utils`) finds the page's regions with the model, has
the model read each, and mends what comes back; the regions become grounding
blocks in reading order. Page headers, footers, page numbers and side text are
left out.
"""

import asyncio
import base64
import io
import os

import adapter

MODEL = "opendatalab/MinerU2.5-Pro-2605-1.2B"
SERVED = os.environ.get("MINERU_SERVED_MODEL", "mineru")

LEFT_OUT = {"header", "footer", "page_number", "aside_text", "phonetic"}
PICTURES = {"image", "chart", "image_block"}
CAPTIONS = {"caption", "table_caption", "image_caption", "code_caption"}
FOOTNOTES = {"footnote", "table_footnote", "image_footnote", "page_footnote"}
EQUATIONS = {"equation", "equation_block"}

_client = None


def grounded(regions):
    """MinerU's regions (`type`, `bbox` from 0 to 1, `content`) as grounding blocks."""
    out = []
    text = None
    for region in regions:
        kind, box = region["type"], [1000 * v for v in region["bbox"]]
        if kind in LEFT_OUT:
            continue
        if kind in PICTURES:
            out.append(adapter.block("image", box))
            continue
        content = (region.get("content") or "").strip()
        if not content:
            continue
        if kind == "text" and region.get("merge_prev") and text is not None:
            # The rest of a paragraph, from the next column.
            out[text] += " " + content
            continue
        if kind in {"title", "doc_title", "paragraph_title"}:
            marks = "##" if kind == "paragraph_title" else "#"
            content = content if content.startswith("#") else f"{marks} {' '.join(content.split())}"
            out.append(adapter.block("title", box, content))
        elif kind in EQUATIONS:
            content = content.removeprefix("\\[").removesuffix("\\]").strip()
            out.append(adapter.block("formula", box, f"$$\n{content}\n$$"))
        elif kind == "table":
            out.append(adapter.block("table", box, content))
        elif kind in CAPTIONS:
            out.append(adapter.block("caption", box, content))
        elif kind in FOOTNOTES:
            out.append(adapter.block("footnote", box, content))
        elif kind in {"code", "algorithm"}:
            out.append(adapter.block("code", box, content))
        else:
            out.append(adapter.block("text", box, content))
            if kind == "text":
                text = len(out) - 1
    return out


async def ready():
    global _client
    await adapter.vllm_answers()
    if _client is None:
        from mineru_vl_utils import MinerUClient

        _client = await asyncio.to_thread(
            MinerUClient,
            backend="http-client",
            model_name=SERVED,
            server_url=adapter.VLLM.removesuffix("/v1"),
            use_tqdm=False,
        )
    return True


def parse(body):
    from PIL import Image

    image = Image.open(io.BytesIO(base64.b64decode(adapter.image_data(body)))).convert("RGB")
    return image


async def read_page(image):
    return grounded(await _client.aio_two_step_extract(image)), False


app = adapter.serve(MODEL, ready, parse, read_page)

if __name__ == "__main__":
    adapter.run(app, "mineru")
