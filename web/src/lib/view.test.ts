import { describe, expect, it } from "vitest";
import { docDisplay, docState, doneShare, folderName, pageTime, pagesChoice, pagesFor, progress, scopeLabel, spanLabel, tabTitle, timeLeftWords, type Scope } from "./view";

describe("pageTime", () => {
  it("shows tenths under ten seconds, whole seconds above", () => {
    expect(pageTime(6400)).toBe("6.4 s");
    expect(pageTime(71_400)).toBe("71 s");
  });
});

describe("documents", () => {
  it("reads a document's state", () => {
    expect(docState({ running: true, done: 41, pages: 41 })).toBe("running");
    expect(docState({ running: false, done: 41, pages: 41 })).toBe("done");
    expect(docState({ running: false, done: 12, pages: 120 })).toBe("partial");
    expect(docState({ running: false, done: 0, pages: 3 })).toBe("none");
    expect(docState({ running: false, done: 0, pages: 0 })).toBe("none");
  });

  it("counts a running job's own pages, and an empty document as none done", () => {
    const book = { done: 52, pages: 518, job: { done: 12, total: 40 } };
    expect(progress(book)).toEqual({ done: 12, total: 40 });
    expect(doneShare(progress(book))).toBe(0.3);
    // Once it ends, all the pages again.
    expect(progress({ ...book, job: undefined })).toEqual({ done: 52, total: 518 });
    expect(doneShare(progress({ done: 0, pages: 0 }))).toBe(0);
  });

  it("says about how long is left", () => {
    expect(timeLeftWords(20_000)).toBe("under a minute left");
    expect(timeLeftWords(3 * 60_000)).toBe("about 3 min left");
    expect(timeLeftWords(80 * 60_000)).toBe("about 1 h 20 min left");
    expect(timeLeftWords(118 * 60_000)).toBe("about 2 h left");
  });

  it("names a folder by its last part", () => {
    expect(folderName("/Users/hb/Documents/obsidian")).toBe("obsidian");
    expect(folderName("/Users/hb/notes/")).toBe("notes");
  });
});

describe("the Pages choice", () => {
  it("names the pages Run will convert", () => {
    expect(scopeLabel({ scope: "page", range: "", current: 4, total: 12, redo: [] })).toBe("Page 4");
    expect(scopeLabel({ scope: "all", range: "", current: 4, total: 12, redo: [] })).toBe("All 12 pages");
    expect(scopeLabel({ scope: "all", range: "", current: 1, total: 1, redo: [] })).toBe("All");
    expect(scopeLabel({ scope: "range", range: "2-3", current: 1, total: 12, redo: [] })).toBe("Pages 2–3");
    expect(scopeLabel({ scope: "range", range: " 5 ", current: 1, total: 12, redo: [] })).toBe("Page 5");
  });
  it("counts the pages to redo", () => {
    expect(scopeLabel({ scope: "redo", range: "", current: 1, total: 12, redo: [4] })).toBe("Page 4 to redo");
    expect(scopeLabel({ scope: "redo", range: "", current: 1, total: 12, redo: [4,9,11] })).toBe("3 pages to redo");
    expect(spanLabel(2, 3)).toBe("Pages 2–3");
  });
  it("asks Run for the pages it names, or none it can't read", () => {
    const pick = (scope: Scope, range = "") => pagesFor({ scope, range, current: 4, total: 10, redo: [2, 7] });
    expect(pick("page")).toEqual([4]);
    expect(pick("all")).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    expect(pick("redo")).toEqual([2, 7]);
    expect(pick("range", "3–5")).toEqual([3, 4, 5]);
    expect(pick("range", " 7 ")).toEqual([7]);
    for (const bad of ["5-3", "9-11", "x", "0"]) expect(pick("range", bad)).toBeNull();
    expect(pagesFor({ scope: "all", range: "", current: 1, total: 0, redo: [] })).toBeNull();
  });
  it("falls back to All once nothing is left to redo; only a range is a part, only redo reads again", () => {
    const at = (scope: Scope, range = "", redo: number[] = []) => pagesChoice({ scope, range, current: 4, total: 10, redo });
    expect(at("redo").scope).toBe("all");
    expect(at("redo").pages).toHaveLength(10);
    expect(at("redo", "", [3]).again).toBe(true);
    expect(at("all").again).toBe(false);
    expect(at("range", "2–5").part).toEqual([2, 5]);
    expect(at("range", "x").part).toBeUndefined();
    expect(at("page").part).toBeUndefined();
  });
  it("offers To redo only while there are pages to redo", () => {
    const items = (redo: number[]) => pagesChoice({ scope: "all", range: "", current: 1, total: 3, redo }).items.map((i) => i.label);
    expect(items([])).toEqual(["This page", "Range", "All"]);
    expect(items([1, 3])).toEqual(["This page", "Range", "All", "To redo (2)"]);
  });
  it("shows a range it can't read as typed, and Range when empty", () => {
    expect(scopeLabel({ scope: "range", range: "9-2", current: 1, total: 12, redo: [] })).toBe("9-2");
    expect(scopeLabel({ scope: "range", range: "  ", current: 1, total: 12, redo: [] })).toBe("Range");
  });
});

describe("the tab title", () => {
  const doc = (id: string, name: string, done: number, pages: number, running = false) => ({ id, name, pages, done, running, failed: 0, addedAt: 0 });
  const paper = doc("a", "paper.pdf", 3, 3);
  const book = doc("b", "book.pdf", 40, 518, true);

  it("shows a running job's own count", () => {
    expect(tabTitle([{ ...book, job: { done: 12, total: 40 } }], "b")).toBe("12/40 · book");
  });

  it("shows the converting document's count, the open one first", () => {
    expect(tabTitle([paper, book], "a")).toBe("40/518 · book");
    expect(tabTitle([{ ...paper, running: true, done: 1 }, book], "a")).toBe("1/3 · paper");
  });

  it("shows the open document otherwise, ticked when its job ended unseen", () => {
    expect(tabTitle([paper], "a")).toBe("paper · Aster");
    expect(tabTitle([paper], "a", true)).toBe("✓ paper · Aster");
    expect(tabTitle([], null)).toBe("Aster");
  });
});

describe("saved conversions across models", () => {
  it("shows a document's saved progress and model even when another engine is active", () => {
    const doc = { running: false, done: 0, pages: 41, conversions: [{ engine: "chandra" as const, done: 41 }] };
    expect(docState(doc)).toBe("done");
    expect(docDisplay(doc, "lightOn")).toEqual({ done: 41, total: 41, engine: "chandra" });
    expect(docDisplay({ ...doc, done: 5, conversions: [{ engine: "lightOn", done: 5 }, { engine: "chandra", done: 41 }] }, "lightOn")).toEqual({
      done: 5,
      total: 41,
      engine: "lightOn",
    });
  });
});
