import { expect, it } from "vitest";
import { ReadingWindow } from "./prefetch";

it("expands only for sustained movement and resets on jumps", () => {
  const w = new ReadingWindow(10);
  w.move(11);
  w.move(11);
  expect(w.nearby()).toEqual([12, 10]);
  w.move(12);
  expect(w.nearby()).toEqual([13, 14, 11, 15]);
  w.move(11);
  expect(w.nearby()).toEqual([10, 12]);
  w.move(10);
  expect(w.nearby()).toEqual([9, 8, 11, 7]);
  expect(w.contains(12)).toBe(false);
  w.move(60);
  expect(w.nearby()).toEqual([61, 59]);
  expect(w.contains(60)).toBe(true);
});
