import type { Engine } from "./api";

function key(engine: Engine, pages: number) {
  // v3: earlier paces were learned from servers elsewhere.
  return `aster.pace.v3.${engine}.${pages >= 160 ? "book" : pages >= 40 ? "chapter" : "short"}`;
}

function observed(engine: Engine, pages: number) {
  try {
    const value = Number(localStorage.getItem(key(engine, pages)));
    if (value > 0 && value < 600) return value;
  } catch {
    return null;
  }
  return null;
}

export function learnRate(engine: Engine, pages: number, seconds: number) {
  if (pages < 10 || seconds < 3 || seconds > pages * 300) return;
  const next = seconds / (pages - 1);
  const previous = observed(engine, pages);
  try {
    localStorage.setItem(key(engine, pages), String(previous ? previous * 0.65 + next * 0.35 : next));
  } catch {
    return;
  }
}

/** Seconds `pages` should take, from earlier runs on this browser; null before there are any. */
export function expected(engine: Engine, pages: number) {
  const rate = observed(engine, pages);
  return rate === null ? null : pages * rate;
}
