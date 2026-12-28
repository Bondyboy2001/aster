// Small pure helpers for the page's views: how a page's time and a
// document's state read.
import type { Doc, Engine, OcrStatus, PageSpan } from "./api";

/** The app's name, as the people using it see it. */
export const APP = "Aster";

/** A page's time as a short number: `4.2 s`, `71 s`. */
export function pageTime(ms: number): string {
  const s = ms / 1000;
  return `${s < 10 ? s.toFixed(1) : Math.round(s)} s`;
}

/** Pages `from` to `to`: `Page 4`, `Pages 2–3`. */
export const spanLabel = (from: number, to: number) => (from === to ? `Page ${from}` : `Pages ${from}–${to}`);

/** How long a block found from the PDF stays marked (and ringed on the
 *  PDF), ms; the markdown's wash fades over it. */
export const FOUND_MS = 1400;

/** What the Pages choice can be: the page showing, a range, all, or the
 *  pages to redo (failed or cut short). */
export type Scope = "page" | "range" | "all" | "redo";

/** The Pages choice: which scope, the range as typed, the page showing,
 *  the document's page count, and the pages to redo. */
type PagesChoice = { scope: Scope; range: string; current: number; total: number; redo: readonly number[] };

/** The pages a typed range (`3–10`, `7`) names within `total`, or null if
 *  it names none. */
export function parseRange(range: string, total: number): PageSpan | null {
  const m = /^\s*(\d+)\s*(?:[-–—]\s*(\d+)\s*)?$/.exec(range);
  if (!m) return null;
  const from = Number(m[1]);
  const to = m[2] === undefined ? from : Number(m[2]);
  return from < 1 || to < from || to > total ? null : [from, to];
}

/** The pages the Pages choice asks Run for, or null if it names none. */
function hasPagesFor({ scope, range, total, redo }: PagesChoice): boolean {
  if (!total) return false;
  if (scope === "page") return true;
  if (scope === "redo") return redo.length > 0;
  if (scope === "all") return true;
  return parseRange(range, total) !== null;
}

export function pagesFor({ scope, range, current, total, redo }: PagesChoice): number[] | null {
  if (!total) return null;
  if (scope === "page") return [current];
  if (scope === "redo") return [...redo];
  const [from, to] = scope === "all" ? [1, total] : (parseRange(range, total) ?? [0, -1]);
  return to < from ? null : Array.from({ length: to - from + 1 }, (_, i) => from + i);
}

/** The Pages choice in effect (To redo falls back to All once nothing is
 *  left to redo): the scope, the pages Run asks for, what the menu reads,
 *  the part Save saves (a range), and whether Run reads done pages again
 *  (redoing reads the cut-short ones again; failed ones aren't cached). */
export function pagesChoice(choice: PagesChoice) {
  const scope: Scope = choice.scope === "redo" && !choice.redo.length ? "all" : choice.scope;
  const pick = { ...choice, scope };
  const items: { id: Scope; label: string }[] = [
    { id: "page", label: "This page" },
    { id: "range", label: "Range" },
    { id: "all", label: "All" },
  ];
  if (choice.redo.length) items.push({ id: "redo", label: `To redo (${choice.redo.length})` });
  return {
    scope,
    /** The menu's items: To redo only while there are pages to redo. */
    items,
    hasPages: hasPagesFor(pick),
    get pages() {
      return pagesFor(pick);
    },
    label: scopeLabel(pick),
    part: scope === "range" ? (parseRange(choice.range, choice.total) ?? undefined) : undefined,
    again: scope === "redo",
  };
}

/** What the Pages choice reads: the pages Run will convert (`Page 4`,
 *  `Pages 2–3`, `All 12 pages`, `3 pages to redo`); a range it can't read
 *  shows as typed. */
export function scopeLabel({ scope, range, current, total, redo }: PagesChoice): string {
  if (scope === "page") return `Page ${current}`;
  if (scope === "all") return total > 1 ? `All ${total} pages` : "All";
  if (scope === "redo") return redo.length === 1 ? `Page ${redo[0]} to redo` : `${redo.length} pages to redo`;
  const span = parseRange(range, total);
  return span ? spanLabel(...span) : range.trim() || "Range";
}

export const docTitle = (name: string) => name.replace(/\.pdf$/i, "");

type DocState = "running" | "done" | "partial" | "none";

export function docState(d: Pick<Doc, "running" | "done" | "pages" | "conversions">): DocState {
  if (d.running) return "running";
  const done = d.done > 0 ? d.done : (d.conversions?.[0]?.done ?? 0);
  if (d.pages > 0 && done >= d.pages) return "done";
  return done > 0 ? "partial" : "none";
}

/** What a document's sidebar row shows: active job progress while running,
 *  the current model's count if it has pages, or the most recent saved
 *  conversion under another model so nothing looks lost on model switches. */
export function docDisplay(
  d: Pick<Doc, "running" | "done" | "pages" | "job" | "conversions">,
  current?: Engine,
): { done: number; total: number; engine?: Engine } {
  if (d.job) return { ...d.job, engine: current };
  if (d.done > 0) {
    const match = d.conversions?.find((c) => c.engine === current);
    return { done: d.done, total: d.pages, engine: match?.engine ?? d.conversions?.[0]?.engine };
  }
  const saved = d.conversions?.[0];
  if (saved) return { done: saved.done, total: d.pages, engine: saved.engine };
  return { done: 0, total: d.pages };
}

/** The browser tab's title: while a document converts, its count first (the
 *  open one if it is converting, else the first that is), so the tab shows
 *  progress from another app; `finished` puts a tick before the open
 *  document's name once its job has ended unseen. */
export function tabTitle(docs: readonly Doc[], open: string | null, finished = false): string {
  const shown = docs.find((d) => d.id === open);
  const busy = shown?.running ? shown : docs.find((d) => d.running);
  if (busy) {
    const { done, total } = progress(busy);
    return `${done}/${total} · ${docTitle(busy.name)}`;
  }
  if (shown) return `${finished ? "✓ " : ""}${docTitle(shown.name)} · ${APP}`;
  return APP;
}

type Count = { done: number; total: number };

/** What a document's count reads: its job's pages done of the pages it was
 *  asked for while one runs (Pages 1–40 of a 518-page book counts to 40),
 *  otherwise its pages done of all. */
export const progress = (d: Pick<Doc, "done" | "pages" | "job">): Count => d.job ?? { done: d.done, total: d.pages };

export const doneShare = ({ done, total }: Count) => (total > 0 ? Math.min(1, done / total) : 0);

/** About how long is left, in words: `under a minute left`, `about 3 min
 *  left`, `about 1 h 20 min left` (to the nearest 10 min past an hour). */
export function timeLeftWords(ms: number): string {
  const min = Math.round(ms / 60_000);
  if (min < 1) return "under a minute left";
  if (min < 60) return `about ${min} min left`;
  const tens = Math.round(min / 10) * 10;
  const h = Math.floor(tens / 60);
  const m = tens % 60;
  return `about ${h} h${m ? ` ${m} min` : ""} left`;
}

/** Why the server refused the connection (a bad key or address), if it did. */
export const refusal = (s: OcrStatus): string | null => (s.state === "unreachable" && s.refused ? s.message : null);

export const folderName = (path: string) => path.replace(/\/+$/, "").split("/").pop() || path;
