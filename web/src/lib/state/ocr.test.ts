import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { STREAM_CLOSED, type Doc, type OcrPage, type OcrStatus } from "../api";
import { FakeServer, json } from "./fakes";
import { DOCS_POLL_MS, FOCUS_EVERY_MS, OcrApp, RECONNECT_MS, WARM_POLL_MS } from "./ocr.svelte";
import type { Choose } from "./ui.svelte";

const doc = (over: Partial<Doc> = {}): Doc => ({ id: "d1", name: "maths.pdf", pages: 3, done: 0, running: false, failed: 0, addedAt: 0, ...over });
const page = (n: number, md = `page ${n}`): OcrPage => ({ page: n, md, figBase: `/api/figures/k${n}/s/`, ms: 1200, tokens: 0, truncated: false, boxes: [], edited: false });

/** Let promises and microtasks settle (timers stay fake). */
const settle = async () => {
  for (let i = 0; i < 100; i++) await Promise.resolve();
};

type Setup = {
  status?: OcrStatus;
  docs?: Doc[];
  cached?: OcrPage[];
  answer?: "ok" | "alt" | null;
};

function setup({ status = { state: "connected" }, docs = [doc()], cached = [], answer = null }: Setup = {}) {
  const server = new FakeServer();
  const state = { status, docs, cached: [...cached] };
  server
    .on("GET /api/status", () => state.status)
    .on("GET /api/docs", () => state.docs)
    .on("GET /api/settings", () => ({ outputDir: "/notes", engine: "lightOn" }))
    .on("GET /api/docs/d1/index", () => ({
      done: state.cached.map((p) => p.page),
      edited: state.cached.filter((p) => p.edited).map((p) => p.page),
      truncated: state.cached.filter((p) => p.truncated).map((p) => p.page),
    }))
    .on("GET /api/docs/d1/pages", () => state.cached)
    .on("POST /api/docs/d1/run", () => undefined)
    .on("POST /api/docs/d1/focus", () => undefined)
    .on("POST /api/docs/d1/stop", () => undefined);
  const toasts: { text: string; tip?: string; href?: string; error?: true }[] = [];
  const questions: Parameters<Choose>[0][] = [];
  const choose: Choose = async (q) => {
    questions.push(q);
    return answer;
  };
  const app = new OcrApp(
    server.api(),
    choose,
    (text, tip, href) => toasts.push(href ? { text, tip, href } : { text, tip }),
    (text, tip) => toasts.push({ text, tip, error: true }),
  );
  return { server, state, app, toasts, questions };
}

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("opening a cached book", () => {
  it("keeps three nearby results and preserves flags for distant pages", async () => {
    const cached = Array.from({ length: 1000 }, (_, i) => page(i + 1));
    cached[999].edited = true;
    cached[999].truncated = true;
    const { app, server, questions } = setup({ docs: [doc({ pages: 1000, done: 1000 })], cached });
    for (const n of [1, 2, 499, 500, 501]) server.on(`GET /api/docs/d1/pages/${n}`, () => cached[n - 1]);
    await app.init();
    const pages = await app.open("d1", 500);
    const loaded = () => [...pages].filter(([, p]) => p.figBase).map(([n]) => n).sort((a,b) => a-b);
    expect(loaded()).toEqual([499, 500, 501]);
    expect(pages.get(1000)).toMatchObject({ edited: true, truncated: true, md: "" });
    expect(await app.run("d1", [1000], true)).toBe(false);
    expect(questions[0].title).toContain("1000");
    app.focus("d1", 1);
    await settle();
    expect(loaded()).toEqual([1, 2]);
    const stream = server.stream("d1");
    stream.send({ kind: "pageDone", page: page(750) });
    expect(pages.get(750)?.md).toBe("");
    expect(server.called("GET /api/docs/d1/pages")).toHaveLength(0);
    await app.copyPages("d1", [6, 9]);
    expect(server.called("GET /api/docs/d1/pages")[0].path).toBe("/api/docs/d1/pages?from=6&to=9");
    app.close("d1");
    expect(pages.size).toBe(0);
  });

  it("keeps only the typed destination, shares the read on Enter and forgets cancelled jumps", async () => {
    const cached = [1, 15, 50, 80].map((n) => page(n));
    const { app, server } = setup({ docs: [doc({ pages: 100, done: cached.length })], cached });
    for (const p of cached) server.on(`GET /api/docs/d1/pages/${p.page}`, () => p);
    await app.init();
    const pages = await app.open("d1", 1);
    app.prepareJump("d1", 15);
    await settle();
    expect(pages.get(15)?.md).toBe("page 15");
    app.prepareJump("d1", 50);
    expect(pages.get(15)?.md).toBe("");
    expect(pages.get(1)?.md).toBe("page 1");
    expect(server.called("POST /api/docs/d1/focus")).toHaveLength(0);
    app.focus("d1", 50);
    app.prepareJump("d1", null);
    await settle();
    expect(pages.get(50)?.md).toBe("page 50");
    expect(server.called("GET /api/docs/d1/pages/50")).toHaveLength(1);
    app.prepareJump("d1", 80);
    app.prepareJump("d1", null);
    await settle();
    expect(pages.get(80)?.md).toBe("");
    expect(server.called("POST /api/docs/d1/run")).toHaveLength(0);
  });

  it("ignores late page reads after navigating away or receiving a live result", async () => {
    const { app, server } = setup({ docs: [doc({ pages: 100, done: 2 })], cached: [page(1), page(99)] });
    let release!: (p: OcrPage) => void;
    const pending = new Promise<OcrPage>((resolve) => (release = resolve));
    server.on("GET /api/docs/d1/pages/1", () => page(1)).on("GET /api/docs/d1/pages/99", () => pending);
    await app.init();
    const pages = await app.open("d1", 1);
    app.focus("d1", 99);
    server.stream("d1").send({ kind: "pageDone", page: page(99, "updated") });
    release(page(99, "old"));
    await settle();
    expect(pages.get(99)?.md).toBe("updated");
    expect(pages.get(1)?.md).toBe("");
  });

  it("shows the remembered page early and keeps edits made before the book arrives", async () => {
    const { app, server } = setup({ docs: [doc({ done: 2 })] });
    let release!: (value: OcrPage[]) => void;
    const book = new Promise<OcrPage[]>((resolve) => (release = resolve));
    server.on("GET /api/docs/d1/pages", () => book)
      .on("GET /api/docs/d1/pages/2", () => page(2))
      .on("PUT /api/docs/d1/pages/2", () => ({ ...page(2, "mine"), edited: true }));
    await app.init();
    const opening = app.open("d1", 2);
    await settle();
    expect(app.pagesOf("d1").get(2)?.md).toBe("page 2");
    await app.editPage("d1", 2, "mine");
    release([page(1), page(2)]);
    const pages = await opening;
    expect(pages.get(1)?.md).toBe("page 1");
    expect(pages.get(2)?.md).toBe("mine");
  });

  it("ignores a late preview and skips it when reopening a loaded page", async () => {
    const { app, server } = setup({ docs: [doc({ done: 1 })], cached: [page(2)] });
    let release!: (value: OcrPage) => void;
    const preview = new Promise<OcrPage>((resolve) => (release = resolve));
    server.on("GET /api/docs/d1/pages/2", () => preview);
    await app.init();
    const pages = await app.open("d1", 2);
    release(page(2, "stale"));
    await settle();
    expect(pages.get(2)?.md).toBe("page 2");
    app.close("d1");
    await app.open("d1", 2);
    expect(server.called("GET /api/docs/d1/pages/2")).toHaveLength(1);
  });
});

describe("the event stream", () => {
  it("takes a state snapshot, then tokens, pageDone and pageFailed", async () => {
    const { app, server } = setup({ cached: [page(1)] });
    await app.init();
    const pages = await app.open("d1");
    expect(pages.get(1)?.state).toBe("done");
    const es = server.stream("d1");
    es.open();
    es.send({ kind: "state", total: 3, done: [1], pending: [3], running: [2], failed: [] });
    expect(pages.get(2)?.state).toBe("running");
    expect(pages.get(3)?.state).toBe("pending");
    expect(app.doc("d1")?.running).toBe(true);

    es.send({ kind: "started", page: 3 });
    es.send({ kind: "tokens", page: 2, text: "$x" });
    es.send({ kind: "tokens", page: 2, text: "^2$" });
    expect(pages.get(2)?.md).toBe("$x^2$");

    es.send({ kind: "pageDone", page: page(2, "$x^2$ done") });
    expect(pages.get(2)).toMatchObject({ state: "done", md: "$x^2$ done", figBase: "/api/figures/k2/s/", ms: 1200 });

    es.send({ kind: "pageFailed", page: 3, message: "boom" });
    expect(pages.get(3)).toMatchObject({ state: "failed", error: "boom" });
  });

  it("ignores tokens that arrive after the page is done", async () => {
    const { app, server } = setup();
    await app.init();
    const pages = await app.open("d1");
    const es = server.stream("d1");
    es.send({ kind: "started", page: 1 });
    es.send({ kind: "tokens", page: 1, text: "partial" });
    es.send({ kind: "pageDone", page: page(1, "final") });
    es.send({ kind: "tokens", page: 1, text: " late" });
    expect(pages.get(1)).toMatchObject({ state: "done", md: "final" });
    // A `started` for a done page (a duplicate) doesn't undo it either.
    es.send({ kind: "started", page: 1 });
    expect(pages.get(1)?.state).toBe("done");
  });

  it("reads the pages once on opening, though the first snapshot comes first", async () => {
    const { app, server, state } = setup({ cached: [page(1)] });
    let release = () => {};
    const gate = new Promise<void>((r) => (release = r));
    server.on("GET /api/docs/d1/pages", () => {
      const now = [...state.cached];
      return gate.then(() => now);
    });
    await app.init();
    const opening = app.open("d1");
    server.stream("d1").send({ kind: "state", total: 3, done: [1], pending: [], running: [], failed: [] });
    release();
    const pages = await opening;
    await settle();
    expect(pages.get(1)?.state).toBe("done");
    expect(server.called("GET /api/docs/d1/pages")).toHaveLength(1);
  });

  it("reads the pages again when the snapshot has some the first reading missed", async () => {
    const { app, server, state } = setup({ cached: [page(1)] });
    let release = () => {};
    const gate = new Promise<void>((r) => (release = r));
    server.on("GET /api/docs/d1/pages", () => {
      const now = [...state.cached];
      return gate.then(() => now);
    });
    await app.init();
    const opening = app.open("d1");
    // Page 2 finished between the reading and the stream opening.
    state.cached = [page(1), page(2)];
    server.stream("d1").send({ kind: "state", total: 3, done: [1, 2], pending: [], running: [], failed: [] });
    release();
    const pages = await opening;
    await settle();
    expect(pages.get(2)).toMatchObject({ state: "done", md: "page 2" });
  });

  it("treats each state as a fresh snapshot", async () => {
    const { app, server, state } = setup();
    await app.init();
    const pages = await app.open("d1");
    const es = server.stream("d1");
    es.send({ kind: "state", total: 3, done: [], pending: [2, 3], running: [1], failed: [] });
    es.send({ kind: "tokens", page: 1, text: "half a page" });
    // While we weren't listening page 1 finished, the job was stopped.
    state.cached = [page(1)];
    es.send({ kind: "state", total: 3, done: [1], pending: [], running: [], failed: [[3, "bad"]] });
    await settle();
    expect(pages.get(1)).toMatchObject({ state: "done", md: "page 1" });
    expect(pages.has(2)).toBe(false);
    expect(pages.get(3)).toMatchObject({ state: "failed", error: "bad" });
    expect(app.doc("d1")?.running).toBe(false);
  });

  it("a running page in a snapshot starts again from nothing", async () => {
    const { app, server } = setup();
    await app.init();
    const pages = await app.open("d1");
    const es = server.stream("d1");
    es.send({ kind: "started", page: 2 });
    es.send({ kind: "tokens", page: 2, text: "before the drop" });
    es.send({ kind: "state", total: 3, done: [], pending: [], running: [2], failed: [] });
    expect(pages.get(2)).toMatchObject({ state: "running", md: "" });
  });

  it("reopens a stream the browser gave up on, and not one it is retrying", async () => {
    const { app, server } = setup();
    await app.init();
    const pages = await app.open("d1");
    const first = server.stream("d1");
    first.open();
    first.send({ kind: "state", total: 3, done: [], pending: [1, 2], running: [], failed: [] });

    // The browser retries on its own: nothing for us to do.
    first.drop(false);
    vi.advanceTimersByTime(RECONNECT_MS * 2);
    expect(server.streams.filter((s) => s.url.endsWith("/d1/events"))).toHaveLength(1);

    // It gave up: a new stream after a pause, whose state is the truth.
    first.drop(true);
    expect(server.streams).toHaveLength(1);
    vi.runOnlyPendingTimers();
    expect(server.streams).toHaveLength(2);
    const second = server.stream("d1");
    expect(second).not.toBe(first);
    second.open();
    second.send({ kind: "state", total: 3, done: [], pending: [2], running: [], failed: [] });
    expect(pages.has(1)).toBe(false);
    expect(pages.get(2)?.state).toBe("pending");

    // Events from the old stream mean nothing now.
    first.send({ kind: "tokens", page: 2, text: "ghost" });
    expect(pages.get(2)?.md).toBe("");
  });

  it("backs off while the server keeps refusing, and stops once the document is closed", async () => {
    const { app, server } = setup();
    await app.init();
    await app.open("d1");
    // Every stream is refused as soon as it opens, for a minute.
    const minute = 60_000;
    for (let t = 0; t < minute; t += RECONNECT_MS / 10) {
      const open = server.streams.filter((s) => s.readyState !== STREAM_CLOSED);
      for (const s of open) s.drop(true);
      vi.advanceTimersByTime(RECONNECT_MS / 10);
    }
    // It keeps trying, but far less often than at the first pause.
    expect(server.streams.length).toBeGreaterThan(2);
    expect(server.streams.length).toBeLessThan(minute / RECONNECT_MS / 2);
    const tried = server.streams.length;
    server.streams.at(-1)!.drop(true);
    app.close("d1");
    vi.advanceTimersByTime(10 * minute);
    expect(server.streams).toHaveLength(tried);
  });

  it("finished drops pages that never ran and re-reads the cache", async () => {
    const { app, server, state } = setup();
    await app.init();
    const pages = await app.open("d1");
    const es = server.stream("d1");
    es.send({ kind: "state", total: 3, done: [], pending: [2, 3], running: [1], failed: [] });
    state.cached = [page(1)];
    es.send({ kind: "finished" });
    await settle();
    expect([...pages.keys()]).toEqual([1]);
    expect(pages.get(1)?.state).toBe("done");
  });

  it("warming events set the status and tokens clear it", async () => {
    const { app, server } = setup();
    await app.init();
    const pages = await app.open("d1");
    const es = server.stream("d1");
    es.send({ kind: "started", page: 1 });
    expect(pages.get(1)?.state).toBe("running");
    es.send({ kind: "warming" });
    expect(app.status.state).toBe("warming");
    // While warming, a page that was running waits.
    expect(pages.get(1)?.state).toBe("pending");
    es.send({ kind: "tokens", page: 1, text: "a" });
    expect(app.status.state).toBe("connected");
    expect(pages.get(1)).toMatchObject({ state: "running", md: "a" });
  });
});

describe("warming and status", () => {
  it("opening a document with pages to do doesn't wake the server; only Run does", async () => {
    const { app, server } = setup({ cached: [page(1)] });
    await app.init();
    await app.open("d1");
    await settle();
    expect(server.called("POST /api/docs/d1/run")).toHaveLength(0);
    expect(app.status.state).toBe("connected");
  });

  it("asks for the status while warming, until it's up", async () => {
    const { app, server, state } = setup({ status: { state: "warming" } });
    await app.init();
    expect(app.status.state).toBe("warming");
    // When it began waking, for the clock in the inspector; kept while it wakes.
    const since = app.warmingSince;
    expect(since).toBe(Date.now());
    const before = server.called("GET /api/status").length;
    await vi.advanceTimersByTimeAsync(WARM_POLL_MS);
    expect(server.called("GET /api/status").length).toBeGreaterThan(before);
    expect(app.warmingSince).toBe(since);
    state.status = { state: "connected" };
    await vi.advanceTimersByTimeAsync(WARM_POLL_MS);
    expect(app.status.state).toBe("connected");
    expect(app.warmingSince).toBeNull();
    const after = server.called("GET /api/status").length;
    await vi.advanceTimersByTimeAsync(WARM_POLL_MS * 5);
    expect(server.called("GET /api/status").length).toBe(after);
  });

  it("an unreachable server at start shows as unreachable", async () => {
    const { server } = setup();
    server.fetch = (async () => {
      throw new TypeError("Failed to fetch");
    }) as typeof fetch;
    const offline = new OcrApp(server.api(), async () => null, () => {}, () => {});
    await offline.init();
    expect(offline.status).toMatchObject({ state: "unreachable", message: "Can't reach Aster", refused: false });
  });

  it("re-reads the list while a job runs", async () => {
    const { app, server, state } = setup({ docs: [doc({ running: true })] });
    await app.init();
    state.docs = [doc({ running: false, done: 3 })];
    await vi.advanceTimersByTimeAsync(DOCS_POLL_MS);
    expect(app.doc("d1")?.done).toBe(3);
    // The job ended: no more polling.
    const after = server.called("GET /api/docs").length;
    await vi.advanceTimersByTimeAsync(DOCS_POLL_MS * 3);
    expect(server.called("GET /api/docs").length).toBe(after);
  });

  it("guesses a job's time left from its pace, once its pages come", async () => {
    const running = (done: number) => [doc({ pages: 518, running: true, job: { done, total: 40 } })];
    const { app, state } = setup({ docs: running(0) });
    await app.init();
    // Waking: nothing done yet, so no guess, and the clock doesn't count it.
    await vi.advanceTimersByTimeAsync(DOCS_POLL_MS * 30);
    expect(app.timeLeft("d1")).toBeNull();
    state.docs = running(2);
    await vi.advanceTimersByTimeAsync(DOCS_POLL_MS);
    expect(app.timeLeft("d1")).toBeNull();
    // 4 pages in two polls (4 s): 36 left take 36 s.
    state.docs = running(4);
    await vi.advanceTimersByTimeAsync(DOCS_POLL_MS);
    expect(app.timeLeft("d1")).toBe(36_000);
    // The job ends: no guess.
    state.docs = [doc({ pages: 518, done: 40 })];
    await vi.advanceTimersByTimeAsync(DOCS_POLL_MS);
    expect(app.timeLeft("d1")).toBeNull();
  });
});

describe("focus", () => {
  it("sends at most one call per window, the latest page at its end", async () => {
    const { app, server } = setup();
    await app.init();
    await app.open("d1");
    await app.run("d1", [1, 2, 3]);
    app.focus("d1", 1);
    app.focus("d1", 2);
    app.focus("d1", 3);
    await settle();
    expect(server.called("POST /api/docs/d1/focus").map((c) => c.body)).toEqual([{ page: 1 }]);
    vi.advanceTimersByTime(FOCUS_EVERY_MS);
    await settle();
    expect(server.called("POST /api/docs/d1/focus").map((c) => c.body)).toEqual([{ page: 1 }, { page: 3 }]);
    vi.advanceTimersByTime(FOCUS_EVERY_MS * 3);
    await settle();
    expect(server.called("POST /api/docs/d1/focus")).toHaveLength(2);
  });

  it("isn't sent when nothing is running", async () => {
    const { app, server } = setup();
    await app.init();
    await app.open("d1");
    app.focus("d1", 2);
    vi.advanceTimersByTime(FOCUS_EVERY_MS * 2);
    await settle();
    expect(server.called("POST /api/docs/d1/focus")).toHaveLength(0);
  });
});

describe("run", () => {
  it("marks the asked pages waiting, leaving done ones done", async () => {
    const { app, server } = setup({ cached: [page(2)] });
    await app.init();
    const pages = await app.open("d1");
    await app.run("d1", [1, 2, 3]);
    expect(server.called("POST /api/docs/d1/run")[0].body).toEqual({ pages: [1, 2, 3] });
    expect(pages.get(1)?.state).toBe("pending");
    expect(pages.get(2)?.state).toBe("done");
    expect(pages.get(3)?.state).toBe("pending");
    expect(app.busy("d1")).toBe(true);
  });

  it("reading done pages again asks for them again and shows them waiting", async () => {
    const { app, server, questions } = setup({ cached: [page(1)] });
    await app.init();
    const pages = await app.open("d1");
    expect(await app.run("d1", [1], true)).toBe(true);
    expect(server.called("POST /api/docs/d1/run")[0].body).toEqual({ pages: [1], again: true });
    expect(pages.get(1)?.state).toBe("pending");
    expect(questions).toEqual([]);
    // The new reading streams in like any page's.
    const es = server.stream("d1");
    es.send({ kind: "started", page: 1 });
    expect(pages.get(1)?.state).toBe("running");
  });

  it("reading an edited page again asks first", async () => {
    const { app, server, questions } = setup({ cached: [{ ...page(1, "mine"), edited: true }], answer: null });
    await app.init();
    await app.open("d1");
    expect(await app.run("d1", [1], true)).toBe(false);
    expect(questions).toEqual([{ title: "Replace your edit of page 1?", ok: "Read again", danger: true }]);
    expect(server.called("POST /api/docs/d1/run")).toHaveLength(0);
  });

});

describe("save", () => {
  it("saves and says so, with the path as the tooltip", async () => {
    const { app, server, toasts } = setup();
    server.on("POST /api/docs/d1/save", () => ({ path: "/notes/maths.md" }));
    await app.init();
    expect(await app.save("d1")).toBe("/notes/maths.md");
    expect(server.called("POST /api/docs/d1/save")[0].body).toEqual({ onlyDone: false });
    expect(toasts).toEqual([{ text: "Saved.", tip: "/notes/maths.md" }]);
  });

  it("an incomplete document: Save done pages", async () => {
    const { app, server, toasts, questions } = setup({ cached: [page(1)], answer: "alt" });
    server.on("POST /api/docs/d1/save", (body) =>
      (body as { onlyDone: boolean }).onlyDone ? { path: "/notes/maths.md" } : json(409, { kind: "incomplete", message: "2 pages missing" }),
    );
    await app.init();
    expect(await app.save("d1")).toBe("/notes/maths.md");
    expect(questions).toHaveLength(1);
    // It says how many pages converting the rest takes on.
    expect(questions[0]).toMatchObject({ ok: "Convert 2 more", alt: "Save done pages" });
    expect(server.called("POST /api/docs/d1/save").map((c) => c.body)).toEqual([{ onlyDone: false }, { onlyDone: true }]);
    expect(toasts.at(-1)).toEqual({ text: "Saved.", tip: "/notes/maths.md" });
  });

  it("an incomplete document with nothing done doesn't offer Save done pages", async () => {
    const { app, server, questions } = setup({ cached: [], answer: null });
    server.on("POST /api/docs/d1/save", () => json(409, { kind: "incomplete", message: "3 pages missing" }));
    await app.init();
    expect(await app.save("d1")).toBeNull();
    expect(questions).toEqual([{ title: "Not every page is converted", ok: "Convert 3 more" }]);
  });

  it("an incomplete document when disconnected offers only Save done pages", async () => {
    const { app, server, questions } = setup({ status: { state: "notConnected" }, cached: [page(1)], answer: "ok" });
    server.on("POST /api/docs/d1/save", (body) =>
      (body as { onlyDone: boolean }).onlyDone ? { path: "/notes/maths.md" } : json(409, { kind: "incomplete", message: "2 pages missing" }),
    );
    await app.init();
    expect(await app.save("d1")).toBe("/notes/maths.md");
    expect(questions).toEqual([{ title: "Not every page is converted", ok: "Save done pages" }]);
    expect(server.called("POST /api/docs/d1/run")).toHaveLength(0);
    expect(server.called("POST /api/docs/d1/save").map((c) => c.body)).toEqual([{ onlyDone: false }, { onlyDone: true }]);
  });

  it("an incomplete document: Convert the rest runs the missing pages and saves when finished, even if closed", async () => {
    const { app, server, state, toasts } = setup({ cached: [page(2)], answer: "ok" });
    server.on("POST /api/docs/d1/save", (body) =>
      (body as { onlyDone: boolean }).onlyDone ? { path: "/notes/maths.md" } : json(409, { kind: "incomplete", message: "missing" }),
    );
    await app.init();
    await app.open("d1");
    const saved = app.save("d1");
    await settle();
    expect(server.called("POST /api/docs/d1/run")[0].body).toEqual({ pages: [1, 3] });
    // Closing the document doesn't lose the save.
    app.close("d1");
    const es = server.stream("d1");
    es.send({ kind: "pageDone", page: page(1) });
    es.send({ kind: "pageDone", page: page(3) });
    state.cached = [page(1), page(2), page(3)];
    expect(server.called("POST /api/docs/d1/save")).toHaveLength(1);
    es.send({ kind: "finished" });
    expect(await saved).toBe("/notes/maths.md");
    expect(server.called("POST /api/docs/d1/save").map((c) => c.body)).toEqual([{ onlyDone: false }, { onlyDone: true }]);
    expect(toasts.at(-1)).toEqual({ text: "Saved.", tip: "/notes/maths.md" });
    // Nobody waits on it now: the stream closes.
    expect(es.readyState).toBe(STREAM_CLOSED);
  });

  it("dismissing the question saves nothing", async () => {
    const { app, server } = setup({ answer: null });
    server.on("POST /api/docs/d1/save", () => json(409, { kind: "incomplete", message: "missing" }));
    await app.init();
    expect(await app.save("d1")).toBeNull();
    expect(server.called("POST /api/docs/d1/save")).toHaveLength(1);
    expect(server.called("POST /api/docs/d1/run")).toHaveLength(0);
  });

  it("other errors are a toast with the server's message", async () => {
    const { app, server, toasts } = setup();
    server.on("POST /api/docs/d1/save", () => json(500, { kind: "io", message: "Disk full" }));
    await app.init();
    expect(await app.save("d1")).toBeNull();
    expect(toasts).toEqual([{ text: "Disk full", tip: undefined, error: true }]);
  });

  it("a note saved before: asks, then replaces it or saves a new one", async () => {
    for (const [answer, mode] of [
      ["ok", "replace"],
      ["alt", "new"],
    ] as const) {
      const { app, server, questions, toasts } = setup({ answer });
      server.on("POST /api/docs/d1/save", (body) =>
        (body as { mode?: string }).mode ? { path: "/notes/maths.md", openUrl: "orchid://open?path=%2Fnotes%2Fmaths.md" } : json(409, { kind: "saved", message: "maths.md" }),
      );
      await app.init();
      expect(await app.save("d1")).toBe("/notes/maths.md");
      expect(questions).toEqual([{ title: "Replace maths.md?", ok: "Replace", alt: "Save as new", danger: false }]);
      expect(server.called("POST /api/docs/d1/save").map((c) => c.body)).toEqual([{ onlyDone: false }, { onlyDone: false, mode }]);
      // The toast opens the note in Orchid.
      expect(toasts).toEqual([{ text: "Saved.", tip: "/notes/maths.md", href: "orchid://open?path=%2Fnotes%2Fmaths.md" }]);
    }
  });

  it("a note edited since it was saved: the question says so", async () => {
    const { app, server, questions, toasts } = setup({ answer: null });
    server.on("POST /api/docs/d1/save", () => json(409, { kind: "savedEdited", message: "maths.md" }));
    await app.init();
    expect(await app.save("d1")).toBeNull();
    expect(questions[0]).toMatchObject({ title: "maths.md has changed since it was saved. Replace it?", ok: "Replace", danger: true });
    expect(server.called("POST /api/docs/d1/save")).toHaveLength(1);
    expect(toasts).toEqual([]);
  });

  it("saving what is already saved says so", async () => {
    const { app, server, toasts } = setup();
    server.on("POST /api/docs/d1/save", () => ({ path: "/notes/maths.md", openUrl: "orchid://open?path=%2Fnotes%2Fmaths.md", unchanged: true }));
    await app.init();
    expect(await app.save("d1")).toBe("/notes/maths.md");
    expect(toasts).toEqual([{ text: "Already saved.", tip: "/notes/maths.md", href: "orchid://open?path=%2Fnotes%2Fmaths.md" }]);
  });

  it("a range saves as a note of its own; missing pages are counted in it", async () => {
    const { app, server, questions } = setup({ cached: [page(2)], answer: "alt" });
    server.on("POST /api/docs/d1/save", (body) =>
      (body as { onlyDone: boolean }).onlyDone ? { path: "/notes/maths p2–3.md" } : json(409, { kind: "incomplete", message: "1 of 2" }),
    );
    await app.init();
    expect(await app.save("d1", [2, 3])).toBe("/notes/maths p2–3.md");
    expect(questions[0]).toMatchObject({ ok: "Convert 1 more" });
    expect(server.called("POST /api/docs/d1/save").map((c) => c.body)).toEqual([
      { onlyDone: false, pages: [2, 3] },
      { onlyDone: true, pages: [2, 3] },
    ]);
  });

  it("a second Save while one is under way joins it", async () => {
    const { app, server } = setup();
    let release = () => {};
    server.on("POST /api/docs/d1/save", () => new Promise((r) => (release = () => r({ path: "/n.md" }))));
    await app.init();
    const a = app.save("d1");
    const b = app.save("d1");
    await settle();
    release();
    expect(await a).toBe("/n.md");
    expect(await b).toBe("/n.md");
    expect(server.called("POST /api/docs/d1/save")).toHaveLength(1);
  });
});

describe("editing", () => {
  it("keeps an edit and drops it again, after asking", async () => {
    const { app, server, questions } = setup({ cached: [page(1)], answer: "ok" });
    server
      .on("PUT /api/docs/d1/pages/1", (body) => ({ ...page(1, (body as { md: string }).md), edited: true, boxes: [] }))
      .on("DELETE /api/docs/d1/pages/1/edit", () => ({ ...page(1), boxes: [{ line: 0, end: 1, box: [1, 2, 3, 4] }] }));
    await app.init();
    const pages = await app.open("d1");
    await app.editPage("d1", 1, "fixed $x$");
    expect(pages.get(1)).toMatchObject({ state: "done", md: "fixed $x$", edited: true, boxes: [] });
    expect(await app.revertPage("d1", 1)).toBe(true);
    expect(questions[0]).toMatchObject({ title: "Discard your edit of page 1?", danger: true });
    expect(pages.get(1)).toMatchObject({ md: "page 1", edited: false, boxes: [{ line: 0, end: 1, box: [1, 2, 3, 4] }] });
  });

  it("running edited pages asks first; declining runs nothing", async () => {
    const edited = { ...page(2, "mine"), edited: true };
    for (const answer of [null, "ok"] as const) {
      const { app, server, questions, state } = setup({ cached: [page(1), edited], answer });
      await app.init();
      const pages = await app.open("d1");
      state.cached = [page(1), page(2)];
      expect(await app.run("d1", [1, 2, 3])).toBe(answer === "ok");
      expect(questions).toEqual([{ title: "Replace your edit of page 2?", ok: "Run", danger: true }]);
      expect(server.called("POST /api/docs/d1/run")).toHaveLength(answer ? 1 : 0);
      await settle();
      // Run: the page's own OCR is back.
      expect(pages.get(2)?.edited).toBe(answer === null);
    }
  });

  it("running pages without edits asks nothing", async () => {
    const { app, questions } = setup({ cached: [page(1)] });
    await app.init();
    await app.open("d1");
    expect(await app.run("d1", [1, 2])).toBe(true);
    expect(questions).toEqual([]);
  });
});

describe("documents", () => {
  it("uploads PDFs as raw bytes with their name, skipping other files", async () => {
    const { app, server, state, toasts } = setup({ docs: [] });
    server.on("POST /api/docs", (_body, url) => {
      const d = doc({ id: "d2", name: decodeURIComponent(url.split("name=")[1]) });
      state.docs = [d];
      return d;
    });
    await app.init();
    const added = await app.add([new File(["%PDF-1.7"], "My notes.pdf", { type: "application/pdf" }), new File(["x"], "a.txt", { type: "text/plain" })]);
    expect(added?.name).toBe("My notes.pdf");
    const call = server.called("POST /api/docs")[0];
    expect(call.path).toBe("/api/docs?name=My%20notes.pdf");
    expect(call.body).toBeInstanceOf(File);
    expect(toasts).toEqual([{ text: "a.txt isn't a PDF", tip: undefined, error: true }]);
    expect(app.docs).toHaveLength(1);
  });

  it("a PDF the server can't read is named in the toast", async () => {
    const { app, server, toasts } = setup({ docs: [] });
    server.on("POST /api/docs", () => json(400, { kind: "badPdf", message: "can't read the PDF: couldn't parse input" }));
    await app.init();
    expect(await app.add([new File(["%PDF"], "broken.pdf", { type: "application/pdf" })])).toBeNull();
    expect(toasts).toEqual([{ text: "broken.pdf isn't a readable PDF", tip: "can't read the PDF: couldn't parse input", error: true }]);
  });

  it("deletes after the in-app question, and closes the stream", async () => {
    const { app, server, state } = setup({ answer: "ok" });
    server.on("DELETE /api/docs/d1", () => {
      state.docs = [];
      return undefined;
    });
    await app.init();
    await app.open("d1");
    const es = server.stream("d1");
    expect(await app.remove("d1")).toBe(true);
    expect(es.readyState).toBe(STREAM_CLOSED);
    expect(app.docs).toEqual([]);
  });

  it("keeps the document when the question is dismissed", async () => {
    const { app, server } = setup({ answer: null });
    await app.init();
    expect(await app.remove("d1")).toBe(false);
    expect(server.called("DELETE /api/docs/d1")).toHaveLength(0);
  });
});

describe("connect", () => {
  it("connecting reports the status without waking the server", async () => {
    const { app, server, state } = setup({ status: { state: "notConnected" } });
    server.on("POST /api/connect", () => {
      state.status = { state: "connected" };
      return state.status;
    });
    await app.init();
    await app.open("d1");
    await app.connect("https://x.modal.run", "secret");
    await settle();
    expect(server.called("POST /api/connect")[0].body).toEqual({ url: "https://x.modal.run", key: "secret" });
    expect(app.status.state).toBe("connected");
  });

  it("another engine shows its own pages, from a fresh stream", async () => {
    const { app, server, state } = setup({ cached: [page(1, "cloud")] });
    server.on("POST /api/engine", () => {
      state.cached = [page(2, "local")];
      return { state: "warming" };
    });
    await app.init();
    const pages = await app.open("d1");
    const before = server.stream("d1");
    expect(pages.get(1)?.md).toBe("cloud");
    await app.useEngine("indra");
    expect(server.called("POST /api/engine")[0].body).toEqual({ engine: "indra" });
    expect(app.status.state).toBe("warming");
    expect(app.settings?.engine).toBe("indra");
    expect(pages.has(1)).toBe(false);
    expect(pages.get(2)?.md).toBe("local");
    expect(before.readyState).toBe(STREAM_CLOSED);
    expect(server.stream("d1")).not.toBe(before);
  });

  it("a refusal rejects with the server's reason", async () => {
    const { app, server } = setup({ status: { state: "notConnected" } });
    server.on("POST /api/connect", () => ({ state: "unreachable", message: "Key refused", refused: true }));
    await app.init();
    await expect(app.connect("https://x", "bad")).rejects.toThrow("Key refused");
    expect(app.status).toMatchObject({ state: "unreachable", refused: true });
  });

  it("opening a document converted with another model switches to that model automatically", async () => {
    const { app, server, state } = setup({
      docs: [{ id: "d1", name: "book.pdf", pages: 3, done: 0, running: false, failed: 0, addedAt: 1, conversions: [{ engine: "chandra", done: 3 }] }],
      cached: [],
    });
    server.on("POST /api/engine", (body) => {
      const engine = (body as { engine: string }).engine;
      if (engine === "chandra") {
        state.docs[0] = { ...state.docs[0], done: 3 };
        state.cached = [{ ...page(1, "from chandra"), engine: "chandra" }];
      }
      return { state: "connected" };
    });
    await app.init();
    const pages = await app.open("d1");
    expect(server.called("POST /api/engine").map((c) => c.body)).toEqual([{ engine: "chandra" }]);
    expect(app.settings?.engine).toBe("chandra");
    expect(pages.get(1)?.md).toBe("from chandra");
    expect(pages.get(1)?.engine).toBe("chandra");
  });

  it("does not auto-switch models while another document is actively converting", async () => {
    const { app, server } = setup({
      docs: [
        { id: "d1", name: "busy.pdf", pages: 3, done: 1, running: true, failed: 0, addedAt: 2 },
        { id: "d2", name: "done.pdf", pages: 3, done: 0, running: false, failed: 0, addedAt: 1, conversions: [{ engine: "chandra", done: 3 }] },
      ],
    });
    await app.init();
    await app.open("d2");
    expect(server.called("POST /api/engine")).toHaveLength(0);
    expect(app.settings?.engine).toBe("lightOn");
  });
});
