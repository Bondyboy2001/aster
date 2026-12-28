// A stand-in for the server's API inside the browser (Playwright routes), for
// UI tests and screenshots without the Rust backend.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { Page, Route } from "@playwright/test";
import type { Doc, EngineInfo, OcrPage, Saved } from "../src/lib/api";

const FIXTURES = fileURLToPath(new URL("../../cloud/fixtures/", import.meta.url));

/** Page 2 of the maths fixture, as the server's markdown would have it. */
export const MATHS_MD = readFileSync(`${FIXTURES}lighton_plain_p2.txt`, "utf8").replace(/^!\[image\]\(image_1\.png\)\n+/, "");

/** A page as the stub keeps it: what the server sends, the boxes and
 *  edited flag left out unless a test needs them. */
type StubPage = Omit<OcrPage, "boxes" | "edited"> & Partial<Pick<OcrPage, "boxes" | "edited">>;
const sent = (p: StubPage): OcrPage => ({ boxes: [], edited: false, ...p });

type Stub = {
  status: unknown;
  docs: Doc[];
  pages: Record<string, StubPage[]>;
  /** Events sent when a document's stream opens. */
  events: Record<string, unknown[]>;
  saves: unknown[];
  saveAnswer: (body: { onlyDone: boolean; mode?: string }) => { status: number; body: Saved | { kind: string; message: string } };
  /** Edits sent (`PUT …/pages/N`) and dropped (`DELETE …/pages/N/edit`). */
  edits: { doc: string; page: number; md: string | null }[];
  stops: string[];
  runs: { pages: number[]; again?: boolean }[];
  focuses: unknown[];
  /** A document's PDF, when not the 3-page maths fixture. */
  files: Record<string, Buffer>;
  /** The engine chosen (`POST /api/engine` changes it). */
  engine: string;
};

/** What Save answers for a note written at `path`. */
export const savedAs = (path: string): Saved => ({ path, openUrl: `orchid://open?path=${encodeURIComponent(path)}`, unchanged: false });

/** A PDF of `n` blank US-letter pages, each with its number. */
export function blankPdf(n: number): Buffer {
  const objs: string[] = [];
  const kids = Array.from({ length: n }, (_, i) => `${4 + 2 * i} 0 R`).join(" ");
  objs.push("<< /Type /Catalog /Pages 2 0 R >>");
  objs.push(`<< /Type /Pages /Kids [${kids}] /Count ${n} >>`);
  objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
  for (let i = 0; i < n; i++) {
    const text = `BT /F1 36 Tf 260 400 Td (${i + 1}) Tj ET`;
    objs.push(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents ${5 + 2 * i} 0 R >>`);
    objs.push(`<< /Length ${text.length} >>\nstream\n${text}\nendstream`);
  }
  let out = "%PDF-1.4\n";
  const offsets: number[] = [];
  objs.forEach((o, i) => {
    offsets.push(out.length);
    out += `${i + 1} 0 obj\n${o}\nendobj\n`;
  });
  const xref = out.length;
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n` + offsets.map((o) => `${String(o).padStart(10, "0")} 00000 n \n`).join("");
  out += `trailer\n<< /Size ${objs.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(out, "latin1");
}

export function defaultStub(): Stub {
  return {
    status: { state: "connected" },
    docs: [
      { id: "a1", name: "Stochastic calculus notes.pdf", pages: 3, done: 1, running: true, failed: 0, addedAt: 3 },
      { id: "b2", name: "Measure theory — chapter 4.pdf", pages: 41, done: 41, running: false, failed: 0, addedAt: 2 },
      { id: "c3", name: "Rough paths.pdf", pages: 120, done: 12, running: false, failed: 0, addedAt: 1 },
    ],
    pages: {
      a1: [{ page: 1, md: MATHS_MD, figBase: "/api/figures/k1/s/", ms: 6400, tokens: 0, truncated: false, boxes: [{ line: 0, end: 1, box: [80, 60, 920, 110] }] }],
    },
    events: {
      a1: [
        { kind: "state", total: 3, done: [1], pending: [3], running: [2], failed: [] },
        { kind: "tokens", page: 2, text: "## 3. Results\n\nThe expected loss is $\\mathbb{E}[\\ell]" },
      ],
    },
    saves: [],
    saveAnswer: () => ({ status: 200, body: savedAs("/Users/hb/notes/Stochastic calculus notes.md") }),
    edits: [],
    stops: [],
    runs: [],
    focuses: [],
    files: {},
    engine: "lightOn",
  };
}

/** Three of the server's engines: one in the cloud, and the local ones, which
 *  read a page the same way every time. */
const ENGINES: EngineInfo[] = [
  { id: "lightOn", label: "LightOnOCR", about: "LightOnOCR runs on Modal and reads maths well.", readAgain: true, connected: true },
  { id: "ocria", label: "OCRia-nano", about: "OCRia-nano runs on this Mac: free and fast, good at tables and layout.", readAgain: false, connected: true },
  { id: "indra", label: "Indra", about: "Indra runs on this Mac: free and fast, but rough on maths.", readAgain: false, connected: true },
];

const json = (route: Route, body: unknown, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });

export async function stubApi(page: Page, stub: Stub) {
  const pdf = readFileSync(`${FIXTURES}maths-3p.pdf`);
  await page.route("**/api/**", async (route) => {
    const url = new URL(route.request().url());
    const method = route.request().method();
    const path = url.pathname;
    const doc = /^\/api\/docs\/([^/]+)/.exec(path)?.[1];
    if (path === "/api/status") return json(route, stub.status);
    if (path === "/api/settings") return json(route, { outputDir: "/Users/hb/notes", engine: stub.engine });
    if (path === "/api/engines") return json(route, ENGINES);
    if (path === "/api/engine") {
      stub.engine = (route.request().postDataJSON() as { engine: Stub["engine"] }).engine;
      return json(route, stub.status);
    }
    if (path === "/api/docs" && method === "GET") return json(route, stub.docs);
    if (!doc) return json(route, { kind: "notFound", message: path }, 404);
    if (path.endsWith("/file")) return route.fulfill({ status: 200, contentType: "application/pdf", body: stub.files[doc] ?? pdf });
    if (path.endsWith("/index")) {
      const pages = stub.pages[doc] ?? [];
      return json(route, {
        done: pages.map(p => p.page),
        edited: pages.filter(p => p.edited).map(p => p.page),
        truncated: pages.filter(p => p.truncated).map(p => p.page),
      });
    }
    if (path.endsWith("/pages")) {
      const query = new URL(route.request().url()).searchParams;
      const from = Number(query.get("from") ?? 1);
      const to = Number(query.get("to") ?? Infinity);
      return json(route, (stub.pages[doc] ?? []).filter(p => from <= p.page && p.page <= to).map(sent));
    }
    if (path.endsWith("/events")) {
      // A long retry, so the browser doesn't reconnect when this body ends.
      const body = "retry: 600000\n\n" + (stub.events[doc] ?? [{ kind: "state", total: 0, done: [], pending: [], running: [], failed: [] }]).map((e) => `event: ocr\ndata: ${JSON.stringify(e)}\n\n`).join("");
      return route.fulfill({ status: 200, headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" }, body });
    }
    if (path.endsWith("/run")) {
      stub.runs.push(route.request().postDataJSON());
      return route.fulfill({ status: 204 });
    }
    if (path.endsWith("/focus")) {
      stub.focuses.push(route.request().postDataJSON());
      return route.fulfill({ status: 204 });
    }
    if (path.endsWith("/stop")) {
      stub.stops.push(doc);
      return route.fulfill({ status: 204 });
    }
    const edit = /\/pages\/(\d+)(\/edit)?$/.exec(path);
    if (edit) {
      const n = Number(edit[1]);
      const list = (stub.pages[doc] ??= []);
      const at = list.findIndex((p) => p.page === n);
      if (method === "GET") return json(route, at < 0 ? null : sent(list[at]));
      if (at < 0) return json(route, { kind: "notFound", message: `page ${n}` }, 404);
      const md = method === "PUT" ? (route.request().postDataJSON() as { md: string }).md : null;
      stub.edits.push({ doc, page: n, md });
      list[at] = md === null ? { ...list[at], edited: false } : { ...list[at], md, edited: true, boxes: [] };
      return json(route, sent(list[at]));
    }
    if (path.endsWith("/save")) {
      const body = route.request().postDataJSON() as { onlyDone: boolean; mode?: string };
      stub.saves.push(body);
      const answer = stub.saveAnswer(body);
      return json(route, answer.body, answer.status);
    }
    if (method === "DELETE") {
      stub.docs = stub.docs.filter((d) => d.id !== doc);
      return route.fulfill({ status: 204 });
    }
    return json(route, { kind: "notFound", message: path }, 404);
  });
  // Figures: a small grey square.
  await page.route("**/api/figures/**", (route) =>
    route.fulfill({
      status: 200,
      contentType: "image/png",
      body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMB/6X1nYQAAAAASUVORK5CYII=", "base64"),
    }),
  );
}
