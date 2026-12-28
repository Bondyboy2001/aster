"""OXR (SoMarkAI/OXR-1.0) behind the API in `adapter.py`. It runs in the OXR
container on Modal (`modal_oxr.py`), next to the vLLM server holding the model
and the D-FINE layout server; `/health` answers once both do.

Each page goes through OXR's own pipeline (layout, reading order, one model
request per block, its clean-up), and the reply is in LightOnOCR's grounding
format, one block per OXR block in reading order: `![label](x1,y1,x2,y2)
markdown`, the box on a 0 to 1000 scale of the page image. A picture is an
`![image](x1,y1,x2,y2)` block, which the app crops into a figure. Page headers
and footers are left out, as OXR leaves them out.

Two things are added to OXR's pipeline. Text the layout model also found
inside a code block, table or formula is dropped (`overlapped`), since the
bigger block holds it already. And each model request is streamed and cut off
as soon as it repeats itself (`loop_start`), then asked once more with OXR's
repetition penalty; a block that still loops keeps its text up to the loop,
and a page with such a block (or one that hit the token limit) ends with
`finish_reason: "length"`, so the app marks it as cut short.
"""

import asyncio
import base64
import contextvars
import os
import re

import cv2
import numpy as np

import adapter
import oxr.pipeline.recognition as recognition
from oxr.pipeline.postprocess.overlap_dedupe import _area as area, _intersection as intersection
from oxr.config.settings import settings
from oxr.model.client import ModelOutput, OXRModelClient, resolve_model_options
from oxr.pipeline.models import Block, BlockType, ContentFormat
from oxr.pipeline.orchestrator import process_decoded_document
from oxr.pipeline.postprocess.assembly_postprocess import _block_to_markdown_part
from oxr.pipeline.postprocess.formula_postprocess import space_markdown_math

MODEL = "SoMarkAI/OXR-1.0"
VLLM = os.environ.get("OXR__OXR_MODEL__URL", "http://127.0.0.1:8080/v1")
DFINE = os.environ.get("OXR__LAYOUT_ANALYZE_MODEL__URL", "http://127.0.0.1:8081")

# OXR's block types as grounding labels.
LABELS = {
    BlockType.TEXT: "text",
    BlockType.TITLE: "title",
    BlockType.CAPTION: "caption",
    BlockType.FOOTNOTE: "footnote",
    BlockType.FORMULA: "formula",
    BlockType.TABLE: "table",
    BlockType.PICTURE: "image",
    BlockType.CHEMICAL_STRUCTURE: "chemical",
    BlockType.CODE_BLOCK: "code",
}


def picture(block, crop, file_name, page_num):
    """A picture's block without saving its crop: the app crops it itself."""
    block.content = "![]()"
    block.format = ContentFormat.MARKDOWN
    return block


recognition.postprocess_picture = picture

# A reply loops when its last LOOP_SPAN characters repeat with a period of at
# most LOOP_PERIOD (so at least 4 rounds).
LOOP_SPAN = 1200
LOOP_PERIOD = 300
# The page's flag, set when one of its blocks was cut short.
cut_short = contextvars.ContextVar("cut_short")


def loop_start(text):
    """Where the loop at the end of `text` begins, after its first round, or
    None when it doesn't end in one."""
    tail = text[-LOOP_SPAN:]
    if len(tail) < LOOP_SPAN:
        return None
    # A period also repeats the tail's last LOOP_SPAN - LOOP_PERIOD characters
    # LOOP_PERIOD - period earlier, so one search finds each candidate, the
    # shortest period first (most text doesn't repeat, and has none).
    rest = tail[LOOP_PERIOD:]
    end = LOOP_SPAN - 1
    while (at := tail.rfind(rest, 0, end)) >= 0:
        period = LOOP_PERIOD - at
        if tail[period:] == tail[:-period]:
            start = len(text) - LOOP_SPAN
            while start > 0 and text[start - 1] == text[start - 1 + period]:
                start -= 1
            return start + period
        end = at + len(rest) - 1
    return None


def streamed(client, prompt, url, options, max_tokens):
    """The model's reply, streamed and cut off at a loop: (text, finish
    reason)."""
    return adapter.streamed(
        client.client,
        loop_start,
        model=client.config.model_name,
        messages=adapter.page_messages(url, prompt),
        temperature=options["temperature"],
        top_p=options["top_p"],
        max_tokens=max_tokens,
        extra_body={"repetition_penalty": options["repetition_penalty"]},
    )


async def call_vision_model(self, prompt, image, timeout, model_options=None, max_tokens=None):
    """OXR's model request, streamed and cut off at a loop (see the module
    notes). Takes the place of `OXRModelClient._call_vision_model`.

    A reply that loops or hits the token limit is asked again once, with OXR's
    own recovery options (its repetition penalty), here rather than in OXR's
    recovery, which has none for code blocks or formulas. Whatever that
    second reply is comes back as "stop", so OXR doesn't ask a third time,
    and a second reply cut short again flags the page."""
    if not self.client:
        raise RuntimeError("OXR model URL is not configured.")
    max_tokens = max_tokens if max_tokens is not None else self.config.max_tokens
    # Encoded once, off the event loop, for both asks.
    url = await asyncio.to_thread(self._image_to_data_url, image)

    def ask(options):
        return asyncio.wait_for(
            streamed(self, prompt, url, resolve_model_options(options), max_tokens), timeout
        )

    text, finish, again = await adapter.asked_twice(
        lambda: ask(model_options),
        lambda: ask(recognition._length_recovery_options(model_options)),
    )
    if not again:
        return ModelOutput(text, finish_reason=finish)
    if finish in adapter.CUT:
        cut_short.get().append(True)
    return ModelOutput(text, finish_reason="stop")


OXRModelClient._call_vision_model = call_vision_model

# What holds a text block the layout model found inside it.
HOLDERS = {BlockType.CODE_BLOCK, BlockType.TABLE, BlockType.FORMULA}
TEXTS = {BlockType.TEXT, BlockType.TITLE, BlockType.CAPTION, BlockType.FOOTNOTE}
# The share of a text block's area inside a holder that makes it a duplicate.
INSIDE = 0.8
# A formula's box of at most this many times a text block's area is the same
# line's.
SAME_SIZE = 1.5
EQUATION_NUMBER = re.compile(r"\(?\d+(\.\d+)*[a-z]?\)?")


def kind(region):
    if region["type"] == "Chemical Equation":
        return BlockType.FORMULA
    return BlockType(region["type"])


def overlapped(typed):
    """The (type, region) pairs without text blocks that lie (mostly) inside a
    code block, table or formula at least as big: the holder's own reading has
    them, e.g. an algorithm's lines read once as text and once as code, or an
    equation number read as text beside its formula's `\\tag`. But plain words
    in a formula's box of about their own size are a line the layout model
    took for a formula (it reads `1) Bit flip Model:` as `1)BitflipModel:`):
    the formula goes instead."""
    holders = [(t, r) for t, r in typed if t in HOLDERS and r["content"].strip()]
    dropped = set()
    for t, r in typed:
        a = area(r["bbox"])
        if t not in TEXTS or a <= 0:
            continue
        for ht, h in holders:
            ha = area(h["bbox"])
            if ha < a or intersection(r["bbox"], h["bbox"]) < INSIDE * a:
                continue
            words = "$" not in r["content"] and not EQUATION_NUMBER.fullmatch(r["content"].strip())
            dropped.add(id(h) if ht == BlockType.FORMULA and words and ha <= SAME_SIZE * a else id(r))
            break
    return [(t, r) for t, r in typed if id(r) not in dropped]


async def ready():
    await adapter.vllm_answers(VLLM)
    dfine = (await adapter.http.get(f"{DFINE}/health")).json()
    return dfine.get("status") == "healthy"


def page_image(body):
    """The request's image, decoded."""
    data = adapter.image_data(body)
    image = cv2.imdecode(np.frombuffer(base64.b64decode(data), np.uint8), cv2.IMREAD_COLOR)
    if image is None:
        raise ValueError("the image can't be decoded")
    return image


def sampling(body):
    """OXR's sampling options from the request: greedy unless it asks for a
    temperature (the app's Read again)."""
    temperature = adapter.temperature(body)
    if not temperature:
        return None
    return {"temperature": temperature, "top_p": float(body.get("top_p") or 1.0)}


def grounded(page):
    """The page's blocks in grounding format, in OXR's reading order."""
    width, height = page["page_size"]["w"], page["page_size"]["h"]
    out = []
    typed = [(kind(r), r) for r in sorted(page["blocks"], key=lambda b: b["idx"])]
    for block_type, region in overlapped(typed):
        content = region["content"].strip()
        if not content:
            continue  # a page header or footer, or an empty block
        x1, y1, x2, y2 = region["bbox"]
        box = [1000 * (v / size) for v, size in ((x1, width), (y1, height), (x2, width), (y2, height))]
        if block_type == BlockType.PICTURE:
            out.append(adapter.block("image", box))
            continue
        if block_type == BlockType.FOOTNOTE:
            # Plain text: a `[^n]:` definition without its reference would be
            # hidden in Obsidian.
            md = content
        else:
            block = Block(region["idx"], block_type, region["bbox"], content, ContentFormat.TEXT)
            md = space_markdown_math(_block_to_markdown_part(block, content)).strip()
        out.append(adapter.block(LABELS.get(block_type, "text"), box, md))
    return out


def parse(body):
    return page_image(body), sampling(body)


async def read_page(request):
    image, options = request
    cut = []
    cut_short.set(cut)
    result = await process_decoded_document(
        [image], "page.png", [], model_options=options, demo=True
    )
    return grounded(result["demo_pages"][0]), bool(cut)


app = adapter.serve(MODEL, ready, parse, read_page, loading="loading the models")

if __name__ == "__main__":
    settings.validate_for_server()
    adapter.run(app, "oxr")
