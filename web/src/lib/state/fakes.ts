// A fake server for tests: fetch answered from a table of routes (each call
// recorded), and an EventSource whose events the test sends.
import { Api, STREAM_CLOSED, type EventStream, type OcrEvent } from "../api";

type Call = { method: string; path: string; body: unknown };
type Handler = (body: unknown, path: string) => unknown | Response | Promise<unknown | Response>;

export class FakeServer {
  calls: Call[] = [];
  routes = new Map<string, Handler>();
  streams: FakeEventSource[] = [];

  /** Answer `METHOD /path` (exact, query left out) with `fn`'s value as JSON
   *  (undefined: 204), or a Response it returns. */
  on(route: string, fn: Handler) {
    this.routes.set(route, fn);
    return this;
  }

  fetch: typeof fetch = async (input, init) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const path = url.split("?")[0];
    let body: unknown = init?.body;
    if (typeof body === "string") body = JSON.parse(body);
    this.calls.push({ method, path: url, body });
    const fn = this.routes.get(`${method} ${path}`);
    if (!fn) return new Response(JSON.stringify({ kind: "notFound", message: `no route ${method} ${path}` }), { status: 404 });
    const out = await fn(body, url);
    if (out instanceof Response) return out;
    if (out === undefined) return new Response(null, { status: 204 });
    return new Response(JSON.stringify(out), { status: 200, headers: { "Content-Type": "application/json" } });
  };

  api() {
    const server = this;
    class Bound extends FakeEventSource {
      constructor(url: string) {
        super(url);
        server.streams.push(this);
      }
    }
    return new Api(this.fetch, Bound);
  }

  /** Calls to `METHOD /path` so far. */
  called(route: string): Call[] {
    const [method, path] = route.split(" ");
    return this.calls.filter((c) => c.method === method && c.path.split("?")[0] === path);
  }

  /** The newest stream that is open for document `id`. */
  stream(id: string): FakeEventSource {
    const s = [...this.streams].reverse().find((s) => s.url === `/api/docs/${id}/events` && s.readyState !== STREAM_CLOSED);
    if (!s) throw new Error(`no open stream for ${id}`);
    return s;
  }
}

export const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

class FakeEventSource implements EventStream {
  readyState = 0;
  onerror: ((e: Event) => void) | null = null;
  onopen: ((e: Event) => void) | null = null;
  #listeners = new Map<string, ((e: MessageEvent) => void)[]>();

  constructor(readonly url: string) {}

  addEventListener(type: string, fn: (e: MessageEvent) => void) {
    this.#listeners.set(type, [...(this.#listeners.get(type) ?? []), fn]);
  }

  close() {
    this.readyState = STREAM_CLOSED;
  }

  open() {
    this.readyState = 1;
    this.onopen?.(new Event("open"));
  }

  send(e: OcrEvent) {
    for (const fn of this.#listeners.get("ocr") ?? []) fn(new MessageEvent("ocr", { data: JSON.stringify(e) }));
  }

  /** The connection dropped; `gaveUp` as the browser does after a bad answer. */
  drop(gaveUp: boolean) {
    this.readyState = gaveUp ? STREAM_CLOSED : 0;
    this.onerror?.(new Event("error"));
  }
}
