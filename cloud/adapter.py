"""What the cloud adapters (`oxr_server.py`, `paddle_server.py`) share: just
enough of the OpenAI-compatible API that the app talks to LightOnOCR with,
around a model that reads a page its own way.

    GET  /health                     200 once the model answers (no key)
    GET  /v1/models                  the model list
    POST /v1/chat/completions        one page image in, streamed reply out

Each adapter gives `serve` how to tell its model is up, how to take a request
apart and how to read the page into blocks; the reply starts at once with
SSE keepalive comments while the page is read, then goes back as one SSE
chunk per block. Also here: the streaming loop that cuts a reply off at a
loop, the retry once a reply is cut short, the grounding line, and `--proxy`
for `modal_surya.py`, `modal_chandra.py`, `modal_xiaomi.py`, and
`modal_unlimited.py`.

It runs in OXR's venv, the paddle venv, and the base image's Python, so it
imports only fastapi, httpx and uvicorn.
"""

import asyncio
import hmac
import json
import os
import sys
import time

import httpx
import uvicorn
from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse, StreamingResponse

KEY = os.environ.get("ORCHID_OCR_KEY", "")
# The vLLM server beside the adapter, for Datalab's models and Xiaomi's.
VLLM = os.environ.get("VLLM_URL", "http://127.0.0.1:8080/v1")
# A reply's finish reasons that mean it was cut short.
CUT = ("loop", "length")
# How often (in characters) the streamed reply is checked for a loop.
CHECK_EVERY = 200

http = httpx.AsyncClient(timeout=3.0, trust_env=False)


def page_messages(url, prompt):
    """One user message: the page image (a data URL), then the prompt."""
    return [
        {
            "role": "user",
            "content": [
                {"type": "image_url", "image_url": {"url": url}},
                {"type": "text", "text": prompt},
            ],
        }
    ]


async def streamed(client, loops, **request):
    """The model's reply to `request` (a chat completion), streamed: (text,
    finish reason), the reason "loop" when `loops(text)` found it ends in a
    loop (and the text then ends where the loop began)."""
    stream = await client.chat.completions.create(stream=True, **request)
    text, checked, finish = "", 0, "unknown"
    try:
        async for chunk in stream:
            if not chunk.choices:
                continue
            choice = chunk.choices[0]
            text += choice.delta.content or ""
            finish = choice.finish_reason or finish
            if len(text) - checked >= CHECK_EVERY or choice.finish_reason:
                checked = len(text)
                start = loops(text)
                if start is not None:
                    return text[:start], "loop"
    finally:
        # Stops the request in vLLM if it is still generating.
        await stream.close()
    return text, finish


async def asked_twice(first, again):
    """`first()`'s reply, or `again()`'s when that one was cut short (looped
    or hit the token limit): (text, finish reason, whether it asked again)."""
    text, finish = await first()
    if finish not in CUT:
        return text, finish, False
    text, finish = await again()
    return text, finish, True


def image_data(body):
    """The base64 data of the request's (first) image."""
    for message in body.get("messages", []):
        for part in message.get("content", []):
            if isinstance(part, dict) and part.get("type") == "image_url":
                head, _, data = part["image_url"]["url"].partition(",")
                if not head.endswith(";base64"):
                    raise ValueError("the image must be a base64 data URL")
                return data
    raise ValueError("no image in the request")


def temperature(body):
    """The request's temperature: greedy unless the app asks for one (its
    Read again)."""
    return max(float(body.get("temperature") or 0), 0.0)


def block(label, box, md=None):
    """A grounding block: `![label](x1,y1,x2,y2) markdown`, the box on a 0 to
    1000 scale (clamped to it), or just `![label](box)` for a picture."""
    box = ",".join(str(round(min(max(v, 0.0), 1000.0))) for v in box)
    return f"![{label}]({box})" if md is None else f"![{label}]({box}) {md}"


async def vllm_answers(url=VLLM):
    """True once vLLM at `url` lists its models."""
    (await http.get(f"{url}/models")).raise_for_status()
    return True


def error(code, message):
    return JSONResponse({"error": {"message": message, "code": code}}, status_code=code)


def authorized(request):
    given = request.headers.get("authorization", "")
    return bool(KEY) and hmac.compare_digest(given, f"Bearer {KEY}")


async def keepalive(task, every=15.0):
    """SSE comments until `task` is done. The reply starts at once, so Modal
    never answers 303 to a page still being read after 150 s; the app skips
    `:` lines. A dropped connection ends the stream, which cancels `task`."""
    while not task.done():
        await asyncio.wait({task}, timeout=every)
        if not task.done():
            yield ": keepalive\n\n"


def failed(e):
    """An error event after the reply has started; the app retries a 502."""
    reply = {"error": {"message": f"{type(e).__name__}: {e}", "code": 502}}
    return f"data: {json.dumps(reply)}\n\n"


def reply(model, page, every=15.0):
    """The page as a streamed chat completion: keepalive comments while
    `await page()` (the page's blocks and whether it was cut short) runs,
    every `every` seconds, then one chunk per block, ending `length` when the
    page was cut short. Should `page` fail, the reply is an error event
    instead."""
    made = int(time.time())

    def event(delta, finish=None):
        chunk = {
            "object": "chat.completion.chunk",
            "created": made,
            "model": model,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        }
        return f"data: {json.dumps(chunk)}\n\n"

    async def stream():
        task = asyncio.create_task(page())
        try:
            async for beat in keepalive(task, every):
                yield beat
            blocks, cut = task.result()
        except Exception as e:  # the app retries the page
            yield failed(e)
            return
        finally:
            task.cancel()
        for i, text in enumerate(blocks):
            yield event({"content": ("\n\n" if i else "") + text})
        yield event({}, "length" if cut else "stop")
        yield "data: [DONE]\n\n"

    return StreamingResponse(
        stream(), media_type="text/event-stream", headers={"Cache-Control": "no-cache"}
    )


def serve(model, ready, parse, read, loading="loading the model"):
    """The adapter's app for `model`. `/health` answers once `await ready()`
    is true (an HTTP error or a bad answer counts as not yet). A page request
    is `parse(body)`, run off the event loop (a ValueError, KeyError or
    TypeError is the request's fault, 400), then `await read(parsed)`, which
    gives the page's blocks and whether it was cut short. The reply starts at
    once with keepalives while the page is read (`reply`); an error reading
    it is a 502 error event in the stream, and the app retries the page."""
    app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None)
    up = False

    @app.get("/health")
    async def health():
        nonlocal up
        if not up:
            try:
                up = bool(await ready())
            except (httpx.HTTPError, ValueError):
                pass
        return JSONResponse({}) if up else error(503, loading)

    @app.get("/v1/models")
    async def models(request: Request):
        if not authorized(request):
            return error(401, "the key was refused")
        return {"object": "list", "data": [{"id": model, "object": "model"}]}

    @app.post("/v1/chat/completions")
    async def completions(request: Request):
        if not authorized(request):
            return error(401, "the key was refused")
        try:
            parsed = await asyncio.to_thread(parse, await request.json())
        except (ValueError, KeyError, TypeError) as e:
            return error(400, str(e))
        return reply(model, lambda: read(parsed))

    return app


def proxy(model, url=VLLM, extra_body=None):
    """Zero-buffering streaming passthrough proxy in front of a local vLLM/SGLang
    server (needed so snapshotted vLLM with VLLM_SERVER_DEV_MODE=1 never
    exposes /sleep or /wake_up on the public port, and so Unlimited-OCR-2 can
    inject SGLang server-side kwargs without a Python parser)."""
    if extra_body is None and os.environ.get("PROXY_EXTRA_BODY_JSON"):
        extra_body = json.loads(os.environ["PROXY_EXTRA_BODY_JSON"])
    app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None)
    stream_http = httpx.AsyncClient(
        limits=httpx.Limits(max_connections=128, max_keepalive_connections=64),
        timeout=httpx.Timeout(connect=10.0, read=600.0, write=120.0, pool=60.0),
        trust_env=False,
    )
    up = False

    @app.get("/health")
    async def health():
        nonlocal up
        if not up:
            try:
                up = bool(await vllm_answers(url))
            except (httpx.HTTPError, ValueError):
                pass
        return JSONResponse({}) if up else error(503, "loading the model")

    @app.get("/v1/models")
    async def models(request: Request):
        if not authorized(request):
            return error(401, "the key was refused")
        return {"object": "list", "data": [{"id": model, "object": "model"}]}

    @app.post("/v1/chat/completions")
    async def completions(request: Request):
        if not authorized(request):
            return error(401, "the key was refused")
        raw = await request.body()
        if extra_body:
            try:
                body = json.loads(raw)
                if not isinstance(body, dict):
                    return error(400, "the request body must be a JSON object")
                raw = json.dumps({**body, **extra_body}).encode()
            except ValueError as e:
                return error(400, str(e))
        req = stream_http.build_request(
            "POST",
            f"{url}/chat/completions",
            content=raw,
            headers={"Content-Type": request.headers.get("content-type", "application/json")},
        )
        try:
            upstream = await stream_http.send(req, stream=True)
        except httpx.HTTPError as e:
            return error(502, f"{type(e).__name__}: {e}")

        async def passthrough():
            try:
                async for chunk in upstream.aiter_bytes():
                    yield chunk
            finally:
                await upstream.aclose()

        return StreamingResponse(
            passthrough(),
            status_code=upstream.status_code,
            media_type=upstream.headers.get("content-type", "text/event-stream"),
            headers={"Cache-Control": "no-cache"},
        )

    return app


def run(app, name):
    """Serve `app` on $PORT, once the key is set."""
    if not KEY:
        raise SystemExit(f"{name}: ORCHID_OCR_KEY is not set")
    uvicorn.run(app, host="0.0.0.0", port=int(os.environ.get("PORT", "8000")), log_level="warning")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "--proxy":
        run(proxy(sys.argv[2]), "proxy")
    else:
        raise SystemExit("usage: python3 adapter.py --proxy <model>")
