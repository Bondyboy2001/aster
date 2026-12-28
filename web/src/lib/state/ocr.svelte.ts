// What the app knows: the server's status, the documents and, per open
// document, each page's progress and result. The Rust server owns the jobs,
// the cache and the network; this follows a document's job over its event
// stream while the document is open (or a save waits on it), and reads the
// finished pages from the cache otherwise. No DOM.
import { ReadingWindow } from "../prefetch";
import { SvelteMap } from "svelte/reactivity";
import {
  Api,
  STREAM_CLOSED,
  errorMessage,
  isApiError,
  type BlockBox,
  type Doc,
  type Engine,
  type EngineInfo,
  type EventStream,
  type OcrEvent,
  type OcrPage,
  type OcrStatus,
  type PageSpan,
  type SaveMode,
  type Settings,
} from "../api";
import { learnRate } from "../cost";
import { forget, lastPage } from "../place";
import type { Choose, Fail, Notify } from "./ui.svelte";

type PageView = {
  state: "pending" | "running" | "done" | "failed";
  md: string;
  /** Where the page's figures are served (`figN.png` is resolved against it); null until done. */
  figBase: string | null;
  ms: number | null;
  tokens: number | null;
  truncated: boolean;
  error: string | null;
  /** The markdown is the reader's own edit. */
  edited: boolean;
  /** Where each block of the markdown is on the page (none once edited). */
  boxes: BlockBox[];
  /** The engine that produced this page, if known. */
  engine?: Engine;
};

type Pages = SvelteMap<number, PageView>;

/** At most one focus call per this many ms; the latest page goes when it ends. */
export const FOCUS_EVERY_MS = 100;
/** While the server is waking (a cold start takes minutes), how often to ask. */
export const WARM_POLL_MS = 1000;
/** While any document's job runs, how often to re-read the list. */
export const DOCS_POLL_MS = 2000;
/** A stream that gave up is reopened after this long, doubling up to the cap. */
export const RECONNECT_MS = 1000;
const RECONNECT_MAX_MS = 10_000;
/** Pages finish in bursts: the list is re-read this long after the first. */
const BURST_MS = 300;
/** Pages a job must have done before its time left is guessed. */
const PACE_PAGES = 3;

/** A page not done yet: live, so a running page's text can grow in place. */
const waiting = (state: PageView["state"]): PageView => {
  const page = $state<PageView>({ state, md: "", figBase: null, ms: null, tokens: null, truncated: false, error: null, edited: false, boxes: [] });
  return page;
};
const finished = (p: OcrPage): PageView => ({
  state: "done",
  md: p.md,
  figBase: p.figBase,
  ms: p.ms,
  tokens: p.tokens,
  truncated: p.truncated,
  error: null,
  edited: p.edited,
  boxes: p.boxes,
  engine: p.engine,
});

// A null figure base on a completed page means only its flags are resident.
const summaries = Array.from({ length: 4 }, (_, flags) => Object.freeze<PageView>({
  state: "done", md: "", figBase: null, ms: null, tokens: null, error: null, boxes: [],
  edited: !!(flags & 1), truncated: !!(flags & 2),
}));
const summary = (p: Pick<PageView, "edited" | "truncated">) => summaries[Number(p.edited) + 2 * Number(p.truncated)];

const WINDOW_THRESHOLD = 64;
type Book = { window: ReadingWindow; destination?: number; reads: Map<number, Promise<void>> };
type Stream = { es: EventStream | null; retry: ReturnType<typeof setTimeout> | null; attempts: number };
type Focus = { sentAt: number; sent: number; later: number | null; timer: ReturnType<typeof setTimeout> | null };

export class OcrApp {
  status = $state<OcrStatus>({ state: "notConnected" });
  docs = $state<Doc[]>([]);
  settings = $state<Settings | null>(null);
  /** The engines that can read pages, as the Model menu lists them. */
  engines = $state<EngineInfo[]>([]);
  /** When the server began waking (ms since 1970), while it is. */
  warmingSince = $state<number | null>(null);

  #api: Api;
  #samples = new Map<string, { start:number; count:number; engine:Engine; size:number }>();

  get reader() { return this.#api; }

  validate?: (id: string, reading: OcrPage) => void;

  async extract(id:string,n:number,text:string) {
    const reading = await this.#api.extract(id,n,text);
    this.#store(id,reading);
    this.#refreshDocsSoon(id);
    this.validate?.(id,reading);
  }

  async accept(id:string, n:number, engine:Engine, base:Engine) {
    const result = await this.#api.choose(id,n,engine,base);
    this.#store(id,result);
    this.validate?.(id,result);
    this.#refreshDocsSoon(id);
  }
  #choose: Choose;
  #notify: Notify;
  #fail: Fail;
  /** The reader keeps short documents between opens and releases books on close. */
  #views = new Map<string, Pages>();
  #books = new Map<string, Book>();
  #open = new Set<string>();
  #streams = new Map<string, Stream>();
  /** Called when a document's job finishes; a document with any is followed even when closed. */
  #onFinished = new Map<string, Set<() => void>>();
  #focus = new Map<string, Focus>();
  /** Saves under way: a second Save joins the first. */
  #saving = new Map<string, Promise<string | null>>();
  /** The latest reading of each document's pages from the cache, while under way. */
  #loads = new Map<string, Promise<void>>();
  #statusPoll: ReturnType<typeof setTimeout> | null = null;
  #docsPoll: ReturnType<typeof setTimeout> | null = null;
  #docsSoon: ReturnType<typeof setTimeout> | null = null;
  /** Each running job's pace: when its pages began coming, and how many were done then. */
  #pace = new Map<string, { at: number; done: number }>();

  constructor(api: Api, choose: Choose, notify: Notify, fail: Fail) {
    this.#api = api;
    this.#choose = choose;
    this.#notify = notify;
    this.#fail = fail;
  }

  async init() {
    const [status, docs, settings, engines] = await Promise.allSettled([this.#api.status(), this.#api.docs(), this.#api.settings(), this.#api.engines()]);
    if (status.status === "fulfilled") this.#setStatus(status.value);
    else this.#setStatus({ state: "unreachable", message: errorMessage(status.reason), refused: false });
    if (docs.status === "fulfilled") this.#setDocs(docs.value);
    if (settings.status === "fulfilled") this.settings = settings.value;
    if (engines.status === "fulfilled") this.engines = engines.value;
  }

  get engine(): EngineInfo | undefined {
    return this.engines.find((e) => e.id === this.settings?.engine);
  }

  /** True while any document has a conversion running. */
  get converting(): boolean {
    return this.docs.some((d) => d.running);
  }

  /** Human-readable name for an engine id. */
  engineLabel(id: Engine | undefined): string {
    if (!id) return "";
    return this.engines.find((e) => e.id === id)?.label ?? id;
  }

  doc(id: string): Doc | undefined {
    return this.docs.find((d) => d.id === id);
  }

  /** A document's pages by number (the same map every time; it updates as pages come in). */
  pagesOf(id: string): Pages {
    let pages = this.#views.get(id);
    if (!pages) {
      pages = new SvelteMap();
      this.#views.set(id, pages);
    }
    return pages;
  }

  /** Save the server's address and key (the key goes no further than the
   *  Rust server). Rejects if the server doesn't accept them. */
  async connect(url: string, key: string) {
    let status: OcrStatus;
    try {
      status = await this.#api.connect(url, key);
    } catch (e) {
      await this.#refreshStatus().catch(() => {});
      throw e;
    }
    this.#setStatus(status);
    if (status.state === "unreachable") throw new Error(status.message);
    await this.#api.engines().then(
      (e) => (this.engines = e),
      () => {},
    );
  }

  /** Read pages with `engine` from now on. Each engine has pages of its own,
   *  so every document shows that engine's pages instead. */
  async useEngine(engine: Engine) {
    if (!(await this.#try(async () => this.#setStatus(await this.#api.useEngine(engine))))) return;
    if (this.settings) this.settings = { ...this.settings, engine };
    clearTimeout(this.#preview?.expires);
    this.#preview = undefined;
    this.#loads.clear();
    for (const book of this.#books.values()) book.reads.clear();
    for (const pages of this.#views.values()) pages.clear();
    for (const id of this.#open) {
      this.#closeStream(id);
      this.#ensureStream(id);
      await this.#try(() => this.#loadPages(id));
    }
    await this.#refreshDocs().catch(() => {});
  }

  async #refreshStatus() {
    this.#setStatus(await this.#api.status());
  }

  /** Store PDFs; resolves with the last one stored (to open it). */
  async add(files: Iterable<File>): Promise<Doc | null> {
    let last: Doc | null = null;
    for (const file of files) {
      if (!isPdfFile(file)) {
        this.#fail(`${file.name} isn't a PDF`);
        continue;
      }
      try {
        const doc = await this.#api.upload(file.name, file);
        this.docs = [doc, ...this.docs.filter((d) => d.id !== doc.id)];
        last = doc;
      } catch (e) {
        if (isApiError(e, "badPdf")) this.#fail(`${file.name} isn't a readable PDF`, e.message);
        else this.#fail(errorMessage(e));
      }
    }
    await this.#refreshDocs().catch(() => {});
    return last;
  }

  /** Delete a document after asking. Resolves true if it went. */
  async remove(id: string): Promise<boolean> {
    const doc = this.doc(id);
    const answer = await this.#choose({ title: `Delete ${doc?.name ?? "this PDF"}?`, ok: "Delete", danger: true });
    if (answer !== "ok") return false;
    try {
      await this.#api.deleteDoc(id);
    } catch (e) {
      this.#fail(errorMessage(e));
      return false;
    }
    this.#open.delete(id);
    this.#onFinished.delete(id);
    this.#closeStream(id);
    this.#clearFocus(id);
    this.#views.get(id)?.clear();
    this.#loads.delete(id);
    this.#views.delete(id);
    this.#books.delete(id);
    forget(id);
    this.docs = this.docs.filter((d) => d.id !== id);
    await this.#refreshDocs().catch(() => {});
    return true;
  }

  nearby(id: string,n:number) {
    const book=this.#books.get(id);
    return book?.window.current===n ? book.window.nearby() : [n+1,n-1];
  }

  async refreshBatch() {
    await this.#refreshDocs();
  }

  async #refreshDocs() {
    if (this.#docsSoon !== null) {
      clearTimeout(this.#docsSoon);
      this.#docsSoon = null;
    }
    if (this.#docsPoll !== null) {
      clearTimeout(this.#docsPoll);
      this.#docsPoll = null;
    }
    this.#setDocs(await this.#api.docs());
  }

  /** Open a document: if it has a saved conversion under another model (and
   *  none under the current one), switch to that model automatically before
   *  loading its pages and event stream. */
  async open(id: string, visible?: number): Promise<Pages> {
    this.#open.add(id);
    if ((this.doc(id)?.pages ?? 0) >= WINDOW_THRESHOLD) {
      this.#books.set(id, { window: new ReadingWindow(visible ?? 1), reads: new Map() });
    }
    const doc = this.doc(id);
    const saved = doc && !doc.running && doc.done === 0 ? doc.conversions?.[0]?.engine : undefined;
    if (saved && saved !== this.settings?.engine && !this.converting) {
      try {
        this.#setStatus(await this.#api.useEngine(saved));
        if (!this.#open.has(id)) return this.pagesOf(id);
        if (this.settings) this.settings = { ...this.settings, engine: saved };
        clearTimeout(this.#preview?.expires);
        this.#preview = undefined;
        this.#loads.clear();
        for (const book of this.#books.values()) book.reads.clear();
        for (const pages of this.#views.values()) pages.clear();
        await this.#refreshDocs().catch(() => {});
        if (!this.#open.has(id)) return this.pagesOf(id);
      } catch {
        // Keep the current engine if switching was refused (e.g. a job just started).
      }
    }
    this.#ensureStream(id);
    await this.#try(() => this.#loadPages(id, visible));
    return this.pagesOf(id);
  }

  /** Stop following a document without interrupting its job. */
  close(id: string) {
    this.#open.delete(id);
    this.#clearFocus(id);
    if (this.#books.delete(id)) {
      this.#loads.delete(id);
      this.#views.get(id)?.clear();
    }
    if (!this.#onFinished.get(id)?.size) this.#closeStream(id);
  }

  /** Start OCR on `pages` (1-based) of a document. Running a page drops its
   *  edit, so if any has one, ask first. Resolves false if not started.
   *  `again` reads done pages again (their reading can come out differently),
   *  showing them as waiting until the new reading comes. */
  async run(id: string, pages: number[], again = false, engine?: Engine): Promise<boolean> {
    const view = this.pagesOf(id);
    const loading = this.#loads.get(id);
    if (loading && this.#books.has(id) && !(await this.#try(() => loading))) return false;
    const edited = pages.filter((p) => view.get(p)?.edited);
    if (edited.length) {
      const title = edited.length === 1 ? `Replace your edit of page ${edited[0]}?` : `Replace your edits of ${edited.length} pages?`;
      if ((await this.#choose({ title, ok: again ? "Read again" : "Run", danger: true })) !== "ok") return false;
    }
    if (!(await this.#try(() => this.#api.run(id, pages, again, engine)))) return false;
    const size = pages.filter(n => again || view.get(n)?.state !== "done").length;
    if (this.engine && size >= 10) this.#samples.set(id, {start:0,count:0,engine:engine ?? this.engine.id,size});
    for (const p of pages) {
      const page = view.get(p);
      if (!page || page.state === "failed" || again) view.set(p, waiting("pending"));
      else if (page.edited && this.#books.has(id)) view.delete(p);
    }
    this.#ensureStream(id);
    this.#markRunning(id, true);
    // The edits are gone: the pages' own OCR comes back from the cache.
    if (edited.length && !again) void this.#loadPages(id).catch(() => {});
    return true;
  }

  /** Keep `md` as page `page`'s markdown (saved notes use it). Resolves
   *  false if it wasn't kept. */
  async editPage(id: string, page: number, md: string): Promise<boolean> {
    return this.#try(async () => this.#store(id, await this.#api.editPage(id, page, md)));
  }

  /** Drop page `page`'s edit, after asking; back to its OCR. Resolves
   *  whether it went. */
  async revertPage(id: string, page: number): Promise<boolean> {
    if ((await this.#choose({ title: `Discard your edit of page ${page}?`, ok: "Discard", danger: true })) !== "ok") return false;
    return this.#try(async () => this.#store(id, await this.#api.revertPage(id, page)));
  }

  async stop(id: string) {
    await this.#try(() => this.#api.stop(id));
  }

  /** The reader is at `page`: the job does it next. At most one call per
   *  FOCUS_EVERY_MS; the latest page is sent when the window ends. Only while
   *  the document has work under way. */
  focus(id: string, page: number) {
    const book = this.#books.get(id);
    if (book && book.window.current !== page) {
      const view = this.pagesOf(id);
      const previous = [book.window.current,...book.window.nearby()];
      book.window.move(page);
      for (const n of previous) {
        const p = view.get(n);
        if (p?.state === "done" && p.figBase && !book.window.contains(n)) view.set(n, summary(p));
      }
      void this.#try(() => this.#readWindow(id, book));
    }
    if (!this.busy(id)) return;
    const f = this.#focus.get(id) ?? { sentAt: -Infinity, sent: -1, later: null, timer: null };
    this.#focus.set(id, f);
    const wait = f.sentAt + FOCUS_EVERY_MS - Date.now();
    if (wait <= 0) {
      this.#sendFocus(id, f, page);
      return;
    }
    f.later = page;
    f.timer ??= setTimeout(() => {
      f.timer = null;
      const later = f.later;
      f.later = null;
      if (later !== null && later !== f.sent && this.#focus.get(id) === f) this.#sendFocus(id, f, later);
    }, wait);
  }

  /** About how long a document's job has left, in ms, once a few of its
   *  pages have come (null before, or with no job). */
  timeLeft(id: string): number | null {
    const job = this.doc(id)?.job;
    const pace = this.#pace.get(id);
    if (!job || !pace) return null;
    const did = job.done - pace.done;
    if (did < PACE_PAGES) return null;
    return ((job.total - job.done) * (Date.now() - pace.at)) / did;
  }

  /** Whether the document has a job under way (as the list says, or a page waiting). */
  busy(id: string): boolean {
    if (this.doc(id)?.running) return true;
    for (const p of this.#views.get(id)?.values() ?? []) if (p.state === "pending" || p.state === "running") return true;
    return false;
  }

  /** Save the document as a note, or with `part` only those pages, as a
   *  note of their own. If pages are missing, ask whether to convert the rest
   *  first (saved when the job finishes) or to save the done pages. Resolves
   *  with the note's path, or null if not saved. */
  save(id: string, part?: PageSpan): Promise<string | null> {
    const key = part ? `${id}@${part[0]}-${part[1]}` : id;
    const going = this.#saving.get(key);
    if (going) return going;
    const saved = this.#save(id, part).finally(() => this.#saving.delete(key));
    this.#saving.set(key, saved);
    return saved;
  }

  async #save(id: string, part?: PageSpan): Promise<string | null> {
    try {
      return await this.#write(id, false, part);
    } catch (e) {
      if (!isApiError(e, "incomplete")) {
        if (e !== DISMISSED) this.#fail(errorMessage(e));
        return null;
      }
    }
    try {
      const [from, to] = part ?? [1, this.doc(id)?.pages ?? 0];
      const missing = await this.#missing(id, part);
      const doneCount = Math.max(0, to - from + 1) - missing.length;
      const canRun = this.status.state !== "notConnected" && !(this.status.state === "unreachable" && this.status.refused);
      if (!canRun) {
        if (!doneCount) {
          this.#fail("Not connected to the OCR server");
          return null;
        }
        const answer = await this.#choose({ title: "Not every page is converted", ok: "Save done pages" });
        return answer === "ok" ? await this.#write(id, true, part) : null;
      }
      // Say how much converting the rest takes on: a book is hundreds of pages.
      const convert = missing.length ? `Convert ${missing.length} more` : "Convert the rest";
      const answer = await this.#choose({
        title: "Not every page is converted",
        ok: convert,
        ...(doneCount > 0 && { alt: "Save done pages" }),
      });
      if (answer === null) return null;
      if (answer === "alt" || !missing.length) return await this.#write(id, true, part);
      return await this.#convertThenWrite(id, missing, part);
    } catch (e) {
      if (e !== DISMISSED) this.#fail(errorMessage(e));
      return null;
    }
  }

  /** Save; if the note was saved before, ask whether to write over it or
   *  make a new one. Rejects with DISMISSED if the question was. */
  async #write(id: string, onlyDone: boolean, part?: PageSpan, mode?: SaveMode): Promise<string> {
    let saved;
    try {
      saved = await this.#api.save(id, onlyDone, mode, part);
    } catch (e) {
      if (mode || !(isApiError(e, "saved") || isApiError(e, "savedEdited"))) throw e;
      const edited = e.kind === "savedEdited";
      const title = edited ? `${e.message} has changed since it was saved. Replace it?` : `Replace ${e.message}?`;
      const answer = await this.#choose({ title, ok: "Replace", alt: "Save as new", danger: edited });
      if (answer === null) throw DISMISSED;
      return this.#write(id, onlyDone, part, answer === "ok" ? "replace" : "new");
    }
    this.#notify(saved.unchanged ? "Already saved." : "Saved.", saved.path, saved.openUrl);
    return saved.path;
  }

  /** The pages of a document (or of `part` of it) not converted yet. */
  async #missing(id: string, part?: PageSpan): Promise<number[]> {
    const [from, to] = part ?? [1, this.doc(id)?.pages ?? 0];
    const done = new Set((await this.#api.index(id)).done);
    return Array.from({ length: Math.max(0, to - from + 1) }, (_, i) => from + i).filter((n) => !done.has(n));
  }

  /** Run the `missing` pages and save when the job finishes (stopped or
   *  not: whatever got done). The listener keeps the stream open, so closing
   *  the document doesn't lose the save. */
  async #convertThenWrite(id: string, missing: number[], part?: PageSpan): Promise<string> {
    return new Promise<string>((resolve, reject) => {
      // Listening first, so a job that ends at once isn't missed.
      const off = this.#whenFinished(id, () => {
        off();
        this.#write(id, true, part).then(resolve, reject);
      });
      // A run that didn't start has said why already.
      void this.run(id, missing).then((started) => {
        if (started) return;
        off();
        reject(DISMISSED);
      });
    });
  }

  /** Call `fn` whenever the document's job finishes (also when stopped); returns how to stop. */
  #whenFinished(id: string, fn: () => void): () => void {
    const set = this.#onFinished.get(id) ?? new Set();
    this.#onFinished.set(id, set);
    set.add(fn);
    this.#ensureStream(id);
    return () => {
      set.delete(fn);
      if (!set.size && !this.#open.has(id)) this.#closeStream(id);
    };
  }

  #wanted(id: string) {
    return this.#open.has(id) || (this.#onFinished.get(id)?.size ?? 0) > 0;
  }

  #ensureStream(id: string) {
    if (this.#streams.has(id) || !this.#wanted(id)) return;
    const stream: Stream = { es: null, retry: null, attempts: 0 };
    this.#streams.set(id, stream);
    this.#connectStream(id, stream);
  }

  #connectStream(id: string, stream: Stream) {
    const es = this.#api.events(id);
    stream.es = es;
    es.addEventListener("ocr", (m) => {
      if (this.#streams.get(id) !== stream || stream.es !== es) return;
      let e: OcrEvent;
      try {
        e = JSON.parse(m.data) as OcrEvent;
      } catch {
        return;
      }
      this.#on(id, e);
    });
    es.onopen = () => {
      stream.attempts = 0;
    };
    es.onerror = () => {
      // While connecting again by itself the browser keeps the stream; the
      // `state` that follows says where things are. Once it gives up, we
      // open a new one after a pause.
      if (es.readyState !== STREAM_CLOSED || this.#streams.get(id) !== stream || stream.es !== es) return;
      es.close();
      stream.es = null;
      const wait = Math.min(RECONNECT_MAX_MS, RECONNECT_MS * 2 ** stream.attempts++);
      stream.retry = setTimeout(() => {
        stream.retry = null;
        if (this.#streams.get(id) === stream && this.#wanted(id)) this.#connectStream(id, stream);
      }, wait);
    };
  }

  #closeStream(id: string) {
    const stream = this.#streams.get(id);
    if (!stream) return;
    this.#streams.delete(id);
    if (stream.retry) clearTimeout(stream.retry);
    stream.es?.close();
  }

  #on(id: string, e: OcrEvent) {
    const pages = this.pagesOf(id);
    switch (e.kind) {
      case "state": {
        // A fresh snapshot: whatever we thought was waiting or running and
        // isn't any more ended while we weren't listening.
        const pending = new Set(e.pending);
        const running = new Set(e.running);
        const failed = new Map(e.failed);
        for (const [p, page] of [...pages]) {
          if ((page.state === "pending" || page.state === "running") && !pending.has(p) && !running.has(p)) pages.delete(p);
        }
        for (const p of pending) if (pages.get(p)?.state !== "pending" && pages.get(p)?.state !== "done") pages.set(p, waiting("pending"));
        // What a running page streamed before now isn't resent: start it afresh.
        for (const p of running) if (pages.get(p)?.state !== "done") pages.set(p, waiting(this.#serving ? "running" : "pending"));
        for (const [p, error] of failed) if (pages.get(p)?.state !== "done") pages.set(p, { ...waiting("failed"), error });
        // Pages done while we weren't listening come from the cache, unless
        // the reading under way (opening the document) brings them.
        const missing = () => e.done.some((p) => pages.get(p)?.state !== "done");
        if (missing()) {
          const under = this.#loads.get(id) ?? Promise.resolve();
          void under
            .catch(() => {})
            .then(() => (missing() ? this.#loadPages(id) : undefined))
            .catch(() => {});
        }
        this.#markRunning(id, pending.size + running.size > 0);
        break;
      }
      case "warming":
        this.#setStatus({ state: "warming" });
        break;
      case "started": {
        const page = pages.get(e.page);
        if (page?.state === "done") break;
        // A page is handed out before the server is known to be up.
        pages.set(e.page, waiting(this.#serving ? "running" : "pending"));
        break;
      }
      case "tokens": {
        // Text from the model means the server is up.
        this.#awake();
        const page = pages.get(e.page);
        // Late tokens after the page is done (or failed) change nothing.
        if (page?.state === "done" || page?.state === "failed") break;
        // A running page is live, so its text grows in place and only what
        // shows it is told: the whole-document views (hundreds of pages, and
        // tokens for dozens of pages a frame) only care when a state changes.
        if (page?.state === "running") page.md += e.text;
        else {
          const running = waiting("running");
          running.md = e.text;
          pages.set(e.page, running);
        }
        break;
      }
      case "pageDone": {
        const sample = this.#samples.get(id);
        if (sample && ["pending","running"].includes(pages.get(e.page.page)?.state ?? "")) {
          sample.start ||= Date.now();
          sample.count++;
        }
        this.#awake();
        this.#store(id, e.page);
        this.validate?.(id,e.page);
        this.#refreshDocsSoon(id);
        break;
      }
      case "pageFailed":
        if (pages.get(e.page)?.state !== "done") pages.set(e.page, { ...waiting("failed"), error: e.message });
        this.#refreshDocsSoon(id);
        void this.#refreshStatus().catch(() => {});
        break;
      case "finished": {
        const sample = this.#samples.get(id);
        this.#samples.delete(id);
        if (sample && sample.engine === this.engine?.id && sample.count === sample.size)
          learnRate(sample.engine,sample.size,(Date.now()-sample.start)/1000);
        // Pages that never got done (the job was stopped) aren't waiting any more.
        let dropped = false;
        for (const [p, page] of [...pages]) {
          if (page.state === "pending" || page.state === "running") {
            pages.delete(p);
            dropped = true;
          }
        }
        this.#markRunning(id, false);
        if (dropped || pages.size === 0) void this.#loadPages(id).catch(() => {});
        void this.#refreshDocs().catch(() => {});
        void this.#refreshStatus().catch(() => {});
        for (const fn of [...(this.#onFinished.get(id) ?? [])]) fn();
        break;
      }
    }
  }

  /** Do what the reader asked for; a failure is a toast. Resolves whether
   *  it worked. */
  async #try(action: () => Promise<unknown>): Promise<boolean> {
    try {
      await action();
      return true;
    } catch (e) {
      this.#fail(errorMessage(e));
      return false;
    }
  }

  async copyPages(id: string, part?: PageSpan) {
    if (!this.#books.has(id)) {
      return [...this.pagesOf(id)].filter(([n, p]) => p.state === "done" && (!part || (n >= part[0] && n <= part[1])));
    }
    const pages = await this.#api.pages(id, part);
    return pages.map((p) => [p.page, p] as const);
  }

  #store(id: string, p: OcrPage) {
    const book = this.#books.get(id);
    book?.reads.delete(p.page);
    const distant = book ? book.destination !== p.page && !book.window.contains(p.page) : !this.#open.has(id) && (this.doc(id)?.pages ?? 0) >= WINDOW_THRESHOLD;
    this.pagesOf(id).set(p.page, distant ? summary(p) : finished(p));
  }

  // Keep at most one typed destination outside the reading window. Never move OCR focus until Enter.
  prepareJump(id: string, target: number | null) {
    const book = this.#books.get(id);
    if (!book || book.destination === target) return;
    const previous = book.destination;
    book.destination = target ?? undefined;
    if (previous !== undefined && !book.window.contains(previous)) {
      const pages = this.pagesOf(id);
      const old = pages.get(previous);
      if (old?.state === "done" && old.figBase) pages.set(previous, summary(old));
    }
    if (target !== null && !book.window.contains(target)) {
      // A speculative miss is retried normally when the reader commits the jump.
      this.#readPage(id, book, target)?.catch(() => {});
    }
  }

  #readPage(id: string, book: Book, n: number) {
    const pages = this.pagesOf(id);
    const before = pages.get(n);
    if (before?.state !== "done" || before.figBase) return;
    const pending = book.reads.get(n);
    if (pending) return pending;
    const task = this.#api.page(id, n).then((p) => {
      if (this.#books.get(id) !== book || book.reads.get(n) !== task || pages.get(n) !== before) return;
      if (p) this.#store(id, p);
      else pages.delete(n);
    }).finally(() => {
      if (book.reads.get(n) === task) book.reads.delete(n);
    });
    book.reads.set(n, task);
    return task;
  }

  async #readWindow(id: string, book: Book) {
    const numbers = [book.window.current, ...book.window.nearby()];
    await Promise.all(numbers.map((n) => this.#readPage(id, book, n)));
  }

  #preview?: { id: string; page: number; read: Promise<OcrPage | null>; expires: ReturnType<typeof setTimeout> };

  prepareOpen(id: string) {
    const doc = this.doc(id);
    if (!doc?.done || doc.running || doc.pages < WINDOW_THRESHOLD || this.#open.has(id)) return;
    const page = Math.max(1, Math.min(lastPage(id), doc.pages));
    clearTimeout(this.#preview?.expires);
    this.#preview = {
      id,
      page,
      read: this.#api.page(id, page).catch(() => null),
      expires: setTimeout(() => { this.#preview = undefined; }, 500),
    };
  }

  #loadPages(id: string, visible?: number): Promise<void> {
    const book = this.#books.get(id);
    if (book) {
      const pages = this.pagesOf(id);
      const first = book.window.current;
      const pending = this.#preview;
      clearTimeout(pending?.expires);
      this.#preview = undefined;
      const preview = !pages.has(first) && this.doc(id)?.done
        ? (pending?.id === id && pending.page === first ? pending.read : this.#api.page(id, first)).then((p) => {
            if (p && this.#loads.get(id) === load && !pages.has(first)) this.#store(id, p);
          }).catch(() => {})
        : undefined;
      const load: Promise<void> = this.#api.index(id).then(async (index) => {
        await preview;
        if (this.#loads.get(id) !== load) return;
        const edited = new Set(index.edited);
        const truncated = new Set(index.truncated);
        for (const n of index.done) {
          const old = pages.get(n);
          if (old && old.state !== "failed") continue;
          pages.set(n, summary({ edited: edited.has(n), truncated: truncated.has(n) }));
        }
        await this.#readWindow(id, book);
      });
      return this.#track(id, load);
    }
    if (!this.#open.has(id)) return Promise.resolve();
    const pages = this.pagesOf(id);
    const first = visible && !pages.has(visible) && this.doc(id)?.done ? visible : null;
    let preview: PageView | undefined;
    if (first !== null) {
      // The full response is authoritative if the smaller request fails or arrives late.
      void this.#api.page(id, first).then((p) => {
        if (p && this.#loads.get(id) === load && !pages.has(first)) {
          preview = finished(p);
          pages.set(first, preview);
        }
      }).catch(() => {});
    }
    const load: Promise<void> = this.#api.pages(id).then((result) => {
      if (this.#loads.get(id) !== load) return;
      for (const p of result) {
        const cur = pages.get(p.page);
        // An edit or live OCR result may have replaced the preview in the meantime.
        if (p.page === first && cur?.state === "done" && cur !== preview) continue;
        if (
          cur?.state === "done" &&
          cur.md === p.md &&
          cur.edited === p.edited &&
          cur.figBase === p.figBase &&
          cur.engine === p.engine &&
          cur.boxes.length === p.boxes.length
        ) {
          continue;
        }
        pages.set(p.page, finished(p));
      }
    });
    return this.#track(id, load);
  }

  #track(id: string, load: Promise<void>) {
    this.#loads.set(id, load);
    const done = () => {
      if (this.#loads.get(id) === load) this.#loads.delete(id);
    };
    load.then(done, done);
    return load;
  }

  #sendFocus(id: string, f: Focus, page: number) {
    f.sentAt = Date.now();
    f.sent = page;
    f.later = null;
    void this.#api.focus(id, page).catch(() => {});
  }

  #clearFocus(id: string) {
    const f = this.#focus.get(id);
    if (f?.timer) clearTimeout(f.timer);
    this.#focus.delete(id);
  }

  #setStatus(status: OcrStatus) {
    this.status = status;
    if (status.state !== "warming") this.warmingSince = null;
    else this.warmingSince ??= Date.now();
    // While the server is waking or can't be reached, the pages it was doing wait.
    if (!this.#serving) {
      for (const pages of this.#views.values()) {
        for (const [p, page] of pages) if (page.state === "running") pages.set(p, waiting("pending"));
      }
    }
    // Waking takes a while and nothing says when it's done, so ask until it is.
    if (status.state !== "warming" || this.#statusPoll !== null) return;
    this.#statusPoll = setTimeout(() => {
      this.#statusPoll = null;
      if (this.status.state !== "warming") return;
      this.#refreshStatus().catch(() => this.#setStatus(this.status));
    }, WARM_POLL_MS);
  }

  #awake() {
    if (this.status.state === "warming") this.#setStatus({ state: "connected" });
  }

  get #serving() {
    return this.status.state !== "warming" && this.status.state !== "unreachable";
  }

  #markRunning(id: string, running: boolean) {
    const i = this.docs.findIndex((d) => d.id === id);
    // A job that has ended has no count of its own any more.
    if (i >= 0 && this.docs[i].running !== running) this.docs[i] = { ...this.docs[i], running, job: running ? this.docs[i].job : undefined };
    if (running) this.#pollDocs();
  }

  #setDocs(docs: Doc[]) {
    this.docs = docs;
    const now = Date.now();
    for (const d of docs) {
      const pace = this.#pace.get(d.id);
      if (!d.job) this.#pace.delete(d.id);
      // The clock starts again until a page comes (the server may be waking
      // for minutes), and for a new job.
      else if (!pace || d.job.done <= pace.done) this.#pace.set(d.id, { at: now, done: d.job.done });
    }
    this.#pollDocs();
  }

  /** The list's counts move while jobs run, so re-read it until none does. */
  #pollDocs() {
    if (this.#docsPoll !== null || !this.docs.some((d) => d.running)) return;
    this.#docsPoll = setTimeout(() => {
      this.#docsPoll = null;
      this.#refreshDocs().catch(() => this.#pollDocs());
    }, DOCS_POLL_MS);
  }

  /** Pages finish in bursts: one re-read for each burst. */
  #refreshDocsSoon(id: string) {
    if (this.#docsSoon !== null) return;
    this.#docsSoon = setTimeout(() => {
      this.#docsSoon = null;
      void this.#refreshDocs().catch(() => {});
    }, this.#books.has(id) ? 1000 : BURST_MS);
  }

  /** Stop every timer and stream (tests, and leaving the page). */
  dispose() {
    for (const id of [...this.#streams.keys()]) this.#closeStream(id);
    for (const id of [...this.#focus.keys()]) this.#clearFocus(id);
    for (const t of [this.#statusPoll, this.#docsPoll, this.#docsSoon]) if (t) clearTimeout(t);
    this.#statusPoll = this.#docsPoll = this.#docsSoon = null;
  }
}

/** A question dismissed: nothing to report. */
const DISMISSED = new Error("dismissed");

const isPdfFile = (f: File) => f.type === "application/pdf" || /\.pdf$/i.test(f.name);
