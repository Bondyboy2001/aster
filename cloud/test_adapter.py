"""Tests for `adapter.py`, the part the cloud adapters share, so a change to
it is caught here rather than on a Modal redeploy. Run by `check.sh` with
the adapter's own dependencies only:

    uv run --no-project --python 3.12 --with fastapi --with httpx \
        --with uvicorn --with pytest pytest -q cloud
"""

import asyncio
import json
import os
from types import SimpleNamespace

import httpx
import pytest

os.environ["ORCHID_OCR_KEY"] = "test-key"

import adapter  # noqa: E402  (reads the key when imported)
from fastapi.testclient import TestClient  # noqa: E402

AUTH = {"authorization": "Bearer test-key"}
PAGE = "# Title\n\nA paragraph of ordinary text, with $x^2$ in it.\n\n" * 3


# --- streamed and asked_twice -------------------------------------------------


def chunk(content, finish=None):
    choice = SimpleNamespace(delta=SimpleNamespace(content=content), finish_reason=finish)
    return SimpleNamespace(choices=[choice])


class FakeStream:
    """A streamed chat completion: `text` in chunks of `size`, then `finish`."""

    def __init__(self, text, finish, size=37):
        self.chunks = [chunk(text[i : i + size]) for i in range(0, len(text), size)]
        self.chunks.append(SimpleNamespace(choices=[]))  # a usage chunk
        if finish is not None:
            self.chunks.append(chunk(None, finish))
        self.read = 0
        self.closed = False

    def __aiter__(self):
        return self

    async def __anext__(self):
        if self.read == len(self.chunks):
            raise StopAsyncIteration
        self.read += 1
        return self.chunks[self.read - 1]

    async def close(self):
        self.closed = True


class FakeClient:
    """An AsyncOpenAI stand-in that answers each request with the next stream."""

    def __init__(self, *streams):
        self.streams = list(streams)
        self.requests = []
        self.chat = SimpleNamespace(completions=SimpleNamespace(create=self.create))

    async def create(self, **request):
        self.requests.append(request)
        return self.streams.pop(0)


def find_loop(text):
    period = len("again and again ")
    if len(text) < period * 4:
        return None
    tail = text[-period:]
    rounds, at = 0, len(text) - period
    while at >= 0 and text[at : at + period] == tail:
        rounds += 1
        at -= period
    return at + 2 * period if rounds >= 4 else None


def ask(client, **request):
    return asyncio.run(adapter.streamed(client, find_loop, **request))


def test_streamed_returns_the_whole_reply_and_its_finish_reason():
    stream = FakeStream(PAGE, "stop")
    client = FakeClient(stream)
    assert ask(client, model="m", temperature=0.0) == (PAGE, "stop")
    assert client.requests == [{"stream": True, "model": "m", "temperature": 0.0}]
    assert stream.closed


def test_streamed_without_a_finish_reason_says_unknown():
    assert ask(FakeClient(FakeStream(PAGE, None)), model="m") == (PAGE, "unknown")


def test_streamed_cuts_a_loop_off_and_stops_reading():
    looping = PAGE + "again and again " * 2000
    stream = FakeStream(looping, "length")
    text, finish = ask(FakeClient(stream), model="m")
    assert finish == "loop"
    # The text is the reply up to the loop with one round of it kept: at least
    # one round, less than two (rounds are counted back from where the stream
    # was checked, so the kept round may start mid-phrase).
    period = len("again and again ")
    assert looping.startswith(text)
    assert len(PAGE) + period <= len(text) < len(PAGE) + 2 * period
    assert find_loop(text) is None
    assert stream.read < len(stream.chunks)  # cut off before the end
    assert stream.closed  # which stops vLLM generating


def run_twice(*replies):
    calls = []

    def asker(reply):
        async def go():
            calls.append(reply)
            return reply

        return go

    first, again = (asker(r) for r in replies)
    return asyncio.run(adapter.asked_twice(first, again)), calls


def test_a_good_reply_is_not_asked_again():
    result, calls = run_twice(("text", "stop"), ("other", "stop"))
    assert result == ("text", "stop", False)
    assert calls == [("text", "stop")]


@pytest.mark.parametrize("cut", ["loop", "length"])
def test_a_cut_reply_is_asked_once_more(cut):
    result, calls = run_twice(("text", cut), ("better", "stop"))
    assert result == ("better", "stop", True)
    assert len(calls) == 2


def test_a_reply_cut_twice_keeps_the_second():
    result, _ = run_twice(("text", "loop"), ("still", "length"))
    assert result == ("still", "length", True)


# --- request parsing and blocks -----------------------------------------------


def page_body(url="data:image/png;base64,AAAA", **extra):
    return {
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}, {"type": "image_url", "image_url": {"url": url}}]}
        ],
        **extra,
    }


def test_image_data_is_the_data_urls_base64():
    assert adapter.image_data(page_body()) == "AAAA"


@pytest.mark.parametrize(
    "body, message",
    [
        ({"messages": []}, "no image in the request"),
        (page_body("https://example.com/page.png"), "the image must be a base64 data URL"),
    ],
)
def test_image_data_refuses_a_request_without_an_inline_image(body, message):
    with pytest.raises(ValueError, match=message):
        adapter.image_data(body)


@pytest.mark.parametrize("given, temperature", [(None, 0.0), (0.4, 0.4), ("0.7", 0.7), (-1, 0.0)])
def test_temperature_is_greedy_unless_asked(given, temperature):
    assert adapter.temperature({"temperature": given}) == temperature


def test_temperature_refuses_nonsense():
    with pytest.raises(ValueError):
        adapter.temperature({"temperature": "hot"})


def test_blocks_are_in_grounding_format_with_clamped_boxes():
    assert adapter.block("text", (10, 20.4, 500.6, 80), "Hello") == "![text](10,20,501,80) Hello"
    assert adapter.block("image", (-5, 0, 1000.4, 1200)) == "![image](0,0,1000,1000)"
    assert adapter.block("title", (0, 0, 1, 1), "") == "![title](0,0,1,1) "


# --- the app ------------------------------------------------------------------


def chunks(response):
    """The SSE events of a streamed reply, `[DONE]` as None."""
    events = [line[6:] for line in response.text.split("\n\n") if line]
    return [None if e == "[DONE]" else json.loads(e) for e in events]


def app(ready=None, parse=None, read=None, **kw):
    async def always():
        return True

    def parse_image(body):
        return adapter.image_data(body), adapter.temperature(body)

    async def two_blocks(parsed):
        return ["![title](0,0,10,10) # One", "![text](0,10,10,20) Two"], False

    return TestClient(adapter.serve("org/model", ready or always, parse or parse_image, read or two_blocks, **kw))


def test_health_waits_for_the_model_then_stays_up():
    # A fifth ask would raise StopIteration, which the test client re-raises.
    answers = iter([httpx.ConnectError("down"), ValueError("bad json"), False, True])

    async def ready():
        answer = next(answers)
        if isinstance(answer, Exception):
            raise answer
        return answer

    client = app(ready=ready, loading="loading the models")
    for _ in range(3):
        r = client.get("/health")
        assert r.status_code == 503
        assert r.json() == {"error": {"message": "loading the models", "code": 503}}
    assert client.get("/health").status_code == 200
    assert client.get("/health").status_code == 200  # not asked again once up


def test_the_key_is_required_except_for_health():
    client = app()
    assert client.get("/health").status_code == 200
    for headers in ({}, {"authorization": "Bearer wrong"}, {"authorization": "test-key"}):
        assert client.get("/v1/models", headers=headers).status_code == 401
        r = client.post("/v1/chat/completions", headers=headers, json=page_body())
        assert r.status_code == 401
        assert r.json()["error"]["message"] == "the key was refused"


def test_models_lists_the_model():
    r = app().get("/v1/models", headers=AUTH)
    assert r.json() == {"object": "list", "data": [{"id": "org/model", "object": "model"}]}


def test_a_page_streams_one_chunk_per_block_then_stop():
    r = app().post("/v1/chat/completions", headers=AUTH, json=page_body())
    assert r.status_code == 200
    assert r.headers["content-type"].startswith("text/event-stream")
    assert r.headers["cache-control"] == "no-cache"
    events = chunks(r)
    assert events[-1] is None
    contents = [e["choices"][0]["delta"].get("content") for e in events[:-1]]
    assert contents == ["![title](0,0,10,10) # One", "\n\n![text](0,10,10,20) Two", None]
    assert [e["choices"][0]["finish_reason"] for e in events[:-1]] == [None, None, "stop"]
    assert all(e["model"] == "org/model" and e["object"] == "chat.completion.chunk" for e in events[:-1])


def test_a_page_cut_short_ends_length():
    async def cut(parsed):
        return ["![text](0,0,1,1) Some"], True

    events = chunks(app(read=cut).post("/v1/chat/completions", headers=AUTH, json=page_body()))
    assert events[-2]["choices"][0]["finish_reason"] == "length"


def test_an_empty_page_streams_only_its_end():
    async def nothing(parsed):
        return [], False

    events = chunks(app(read=nothing).post("/v1/chat/completions", headers=AUTH, json=page_body()))
    assert len(events) == 2
    assert events[0]["choices"][0] == {"index": 0, "delta": {}, "finish_reason": "stop"}


def test_the_request_reaches_read_as_parsed():
    got = []

    async def keep(parsed):
        got.append(parsed)
        return [], False

    app(read=keep).post("/v1/chat/completions", headers=AUTH, json=page_body(temperature=0.5))
    assert got == [("AAAA", 0.5)]


@pytest.mark.parametrize(
    "request_kwargs, message",
    [
        ({"json": {"messages": []}}, "no image in the request"),
        ({"json": page_body("https://x")}, "the image must be a base64 data URL"),
        ({"json": page_body(temperature="hot")}, "could not convert string to float: 'hot'"),
        ({"content": b"{not json"}, None),
        ({"json": {"messages": 5}}, None),
    ],
)
def test_a_bad_request_is_400(request_kwargs, message):
    r = app().post("/v1/chat/completions", headers=AUTH, **request_kwargs)
    assert r.status_code == 400
    assert r.json()["error"]["code"] == 400
    if message:
        assert r.json()["error"]["message"] == message


def test_a_failed_read_is_a_502_error_event():
    async def broken(parsed):
        raise RuntimeError("vLLM went away")

    r = app(read=broken).post("/v1/chat/completions", headers=AUTH, json=page_body())
    # The reply has started (with keepalives) before the read fails.
    assert r.status_code == 200
    assert chunks(r) == [{"error": {"message": "RuntimeError: vLLM went away", "code": 502}}]


def body(response):
    async def read():
        return "".join([part async for part in response.body_iterator])

    return asyncio.run(read())


def test_a_slow_page_gets_keepalives_until_it_is_read():
    async def slow():
        await asyncio.sleep(0.25)
        return ["![text](0,0,1,1) Late"], False

    text = body(adapter.reply("org/model", slow, every=0.05))
    beats, _, rest = text.rpartition(": keepalive\n\n")
    assert beats.count(": keepalive\n\n") >= 2  # at least 3 in all
    assert set(beats.split(": keepalive\n\n")) == {""}  # nothing else before them
    assert '"content": "![text](0,0,1,1) Late"' in rest
    assert rest.endswith("data: [DONE]\n\n")


def test_a_quick_page_gets_no_keepalive():
    async def quick():
        return [], False

    assert ": keepalive" not in body(adapter.reply("org/model", quick, every=0.05))


def test_proxy_requires_auth_and_blocks_dev_endpoints():
    client = TestClient(adapter.proxy("org/model", url="http://127.0.0.1:1"))
    assert client.get("/v1/models").status_code == 401
    assert client.get("/v1/models", headers=AUTH).json() == {
        "object": "list",
        "data": [{"id": "org/model", "object": "model"}],
    }
    assert client.post("/sleep").status_code == 404
    assert client.post("/wake_up").status_code == 404


def test_proxy_merges_extra_body_when_configured():
    seen = []

    def handler(request: httpx.Request):
        seen.append(json.loads(request.content))
        return httpx.Response(200, content=b"data: [DONE]\n\n", headers={"content-type": "text/event-stream"})

    proxy_app = adapter.proxy("org/model", url="http://upstream/v1", extra_body={"skip_special_tokens": False})
    # Replace the internal AsyncClient transport with MockTransport.
    for route in proxy_app.routes:
        if getattr(route, "path", None) == "/v1/chat/completions":
            stream_http = route.endpoint.__closure__[1].cell_contents
            stream_http._transport = httpx.MockTransport(handler)
            break

    client = TestClient(proxy_app)
    r = client.post("/v1/chat/completions", headers=AUTH, json={"model": "org/model", "stream": True})
    assert r.status_code == 200
    assert seen == [{"model": "org/model", "stream": True, "skip_special_tokens": False}]
