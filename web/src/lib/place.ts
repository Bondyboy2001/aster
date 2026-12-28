// Where the reader was: the document open last and the page each document
// was on, kept in this browser only (a convenience; the page works without
// it, as storage can be blocked or cleared).
const KEY = "aster:place";

type Place = { doc: string | null; pages: Record<string, number> };

function read(): Place {
  try {
    const p = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<Place> | null;
    if (p && typeof p === "object") return { doc: typeof p.doc === "string" ? p.doc : null, pages: p.pages && typeof p.pages === "object" ? p.pages : {} };
  } catch {
    // Unreadable or blocked: start afresh.
  }
  return { doc: null, pages: {} };
}

function write(p: Place) {
  try {
    localStorage.setItem(KEY, JSON.stringify(p));
  } catch {
    // Blocked or full: forgetting is fine.
  }
}

export const lastDoc = (): string | null => read().doc;

export function setLastDoc(id: string | null) {
  write({ ...read(), doc: id });
}

export function lastPage(id: string): number {
  const n = read().pages[id];
  return Number.isInteger(n) && n > 0 ? n : 1;
}

export function setLastPage(id: string, page: number) {
  const p = read();
  write({ ...p, pages: { ...p.pages, [id]: page } });
}

/** Forget a document that was deleted. */
export function forget(id: string) {
  const p = read();
  const pages = { ...p.pages };
  delete pages[id];
  write({ doc: p.doc === id ? null : p.doc, pages });
}
