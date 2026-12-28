import { describe, expect, it } from "vitest";
import { estimate, pagesToRead, usd } from "./cost";

describe("Modal estimates", () => {
  it("counts only uncached pages except on a redo", () => {
    const states = new Map([[1, { state: "done" }], [2, { state: "failed" }]]);
    expect(pagesToRead([1, 2, 3], states, false)).toBe(2);
    expect(pagesToRead([1], states, false)).toBe(0);
    expect(pagesToRead([1, 2], states, true)).toBe(2);
    expect(estimate("surya", 0, 2000)).toMatchObject({ active: 0, session: 0 });
  });
  it("budgets four Chandra startup and idle windows only for longer runs", () => {
    const small = estimate("chandra", 39, 20);
    const large = estimate("chandra", 40, 20);
    expect(small.workers).toBe(1);
    expect(large.workers).toBe(4);
    expect(large.idleSeconds).toBe(120);
    expect(estimate("surya", 160, null).idleSeconds).toBe(30);
    expect(large.session - large.active).toBeCloseTo(4 * (small.session - small.active), 6);
    const capacity = estimate("chandra", 160, 100).capacity!;
    expect(estimate("chandra", capacity, 100).session).toBeLessThanOrEqual(1);
    expect(estimate("chandra", capacity + 1, 100).session).toBeGreaterThan(1);
    expect(small.capacity).toBe(39);
    expect(estimate("surya", 160, null).workers).toBe(1);
  });
  it("separates compute from session overhead and avoids false zeros", () => {
    const book = estimate("surya", 371, 2200);
    expect(usd(book.active)).toBe("$0.04");
    expect(usd(book.session)).toBe("$0.08");
    expect(usd(estimate("indra", 1, null).active)).toBe("<$0.01");
    expect(estimate("indra", 1, null).capacity).toBeNull();
    expect(estimate("nanonets", 1, 0)).toMatchObject({ capacity: 0, hasStartup: false });
    expect(estimate("chandra", 371, 2200).active).toBeGreaterThan(book.active);
    expect(estimate("surya", book.capacity!, 2200).session).toBeLessThanOrEqual(22);
    expect(estimate("surya", book.capacity! + 1, 2200).session).toBeGreaterThan(22);
  });
});
