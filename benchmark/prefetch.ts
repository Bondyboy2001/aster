import { ReadingWindow } from "../web/src/lib/prefetch";

function simulate(trace: number[], adaptive: boolean) {
  const window = new ReadingWindow(trace[0]);
  const ready = new Map<number, number>();
  let hits = 0,
    requests = 0,
    peak = 0;
  for (const [i, page] of trace.entries()) {
    const now = 30 * i;
    if ((ready.get(page) ?? Infinity) <= now) hits++;
    window.move(page);
    const keep = [page, ...(adaptive ? window.nearby() : [page + 1, page - 1])];
    for (const n of ready.keys()) if (!keep.includes(n)) ready.delete(n);
    for (const n of keep) {
      if (ready.has(n)) continue;
      requests++;
      ready.set(n, now + 75);
    }
    peak = Math.max(peak, ready.size);
  }
  return { hits, requests, peak };
}

const forward = Array.from({ length: 100 }, (_, i) => 10 + i);
const reverse = [...forward.slice(0, 50), ...forward.slice(1, 51).reverse()];
const jumps = forward.map((n) => 10 + ((n * 37) % 100));
for (const [name, trace] of Object.entries({ forward, reverse, jumps })) {
  console.log(JSON.stringify({ name, fixed: simulate(trace, false), adaptive: simulate(trace, true) }));
}
