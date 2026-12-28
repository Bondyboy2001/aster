import { describe, it, expect } from "vitest";
import { defaults, flagged, ranges, scores, summarize, type Reading, type Trial } from "./benchmark";
const page: Reading = { page: 1, md: "sample", ms: 700, truncated: false, metrics: { code: 1, text: 1 }, issues: [] };
const trial: Trial = {
  engine: "paddle",
  pages: [page],
  warmup: 2,
  elapsed: 3,
  started: "",
  retries: 0,
  failed: 0,
  trial: 1,
};
describe("benchmark", () => {
  it("renormalizes only applicable dimensions", () => {
    expect(scores([page], defaults).score).toBe(1);
    expect(scores([{ ...page, issues: ["Identifier changed"] }], defaults).score).toBeCloseTo(2 / 3);
    expect(scores([{ ...page, truncated: true }], defaults).score).toBe(0);
    expect(scores([{ ...page, metrics: undefined }], defaults).score).toBeNaN();
  });
  it("keeps runs and user decisions distinct", () => {
    const bad = { ...page, truncated: true, review: "accept" as const, issues: ["Truncated"] };
    expect(flagged(bad)).toBe(false);
    const [r] = summarize(
      [trial, { ...trial, trial: 2, pages: [bad] }],
      [{ page: 1, category: "Code", origin: "Manual", title: "Example", reference: "sample" }],
      defaults,
      { paddle: 0.4 },
    );
    expect(r.score).toBe(0.5);
    expect(r.spread).toBe(0.5);
    expect(r.complete).toBe(0.5);
    expect(r.reviewed).toBe(0.5);
    expect(r.corrections).toBe(0);
    expect(r.ppm).toBe(60);
    expect(r.cost).toBe(0.4);
  });
  it("deduplicates ranges and rejects excess reads", () => {
    expect(ranges("1,1–3,5", 8, 4)).toEqual([1, 2, 3, 5]);
    expect(ranges("1–3,5", 8, 3)).toEqual([]);
    expect(ranges("0", 8, 3)).toEqual([]);
  });
});
