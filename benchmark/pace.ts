import { estimate, learnRate } from "../web/src/lib/cost";
import assert from "node:assert/strict";

// Warm intervals from the two final restores in 2026-12-13-chandra-book.md.
const values = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", { value: { getItem: values.get.bind(values), setItem: values.set.bind(values) } });
const baseline = estimate("chandra", 500, null);
learnRate("chandra", 500, 223.4 - 52.7);
const learned = estimate("chandra", 500, null);
assert.equal(learned.learned, true);
assert.equal(estimate("chandra", 30, null).learned, false);
const actual = 220.3 - 46.8;
console.log(JSON.stringify({ actual, baseline, learned }));
