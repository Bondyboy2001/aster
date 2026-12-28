import { CHANDRA_PARALLEL_THRESHOLD, CHANDRA_WORKERS } from "./generated/shared";
import type { Engine } from "./api";

// Aster's 2026-12-12 controlled study (pages/min) and startup benchmark
// (three-page warm run minus health, first health in seconds).
const timing: Record<Engine, { ppm: number | null; batch: number; startup: number | null }> = {
  lightOn: { ppm: 36.48, batch: 71.68, startup: 124 },
  surya: { ppm: 174.37, batch: 10.95, startup: 113 },
  chandra: { ppm: 32.02, batch: 70.59, startup: 166 },
  xiaomi: { ppm: 184.13, batch: 11.26, startup: 148 },
  unlimited: { ppm: 95.18, batch: 16.29, startup: 328 },
  oxr: { ppm: 107.74, batch: 5.52, startup: 114 },
  paddle: { ppm: 144.08, batch: 5.77, startup: 131 },
  indra: { ppm: 183.22, batch: 2.89, startup: 3.5 },
  ocria: { ppm: 128.07, batch: 6.24, startup: 5.4 },
  glm: { ppm: null, batch: 11.3, startup: 134 },
  nanonets: { ppm: null, batch: 156.4, startup: null },
};

export function pagesToRead(pages: readonly number[], states: ReadonlyMap<number, { state: string }>, again: boolean) {
  if (again) return pages.length;
  let count = 0;
  for (const page of pages) if (states.get(page)?.state !== "done") count++;
  return count;
}

function rateKey(engine: Engine, pages: number) {
  // v2: Chandra's "chapter" pace was learned on one GPU before.
  const version = engine === "chandra" ? "v2" : "v1";
  return `aster.pace.${version}.${engine}.${pages >= 160 ? "book" : pages >= 40 ? "chapter" : "short"}`;
}

function observed(engine: Engine, pages: number) {
  try {
    const value = Number(localStorage.getItem(rateKey(engine, pages)));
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
    localStorage.setItem(rateKey(engine, pages), String(previous ? previous * 0.65 + next * 0.35 : next));
  } catch {
    return;
  }
}

export function estimate(engine: Engine, pages: number, creditCents: number | null) {
  const { ppm, batch, startup } = timing[engine];
  const cpu = engine === "indra" || engine === "ocria";
  // Modal billing rates, USD/hour, 2026-12-12. One container, A10G for GPU estimates.
  const rate = (cpu ? 8 * 0.0473 + 4 * 0.008 : 0.99 + 0.0473 + 8 * 0.008) / 3600;
  const workers = engine === "chandra" && pages >= CHANDRA_PARALLEL_THRESHOLD ? CHANDRA_WORKERS : 1;
  const learned = observed(engine, pages);
  const perPage = learned ? learned * workers : ppm ? 60 / ppm : batch / 3;
  const minimum = engine === "nanonets" ? 0 : batch;
  const seconds = pages ? Math.max(minimum, pages * perPage) : 0;
  const idleSeconds = engine === "chandra" ? 120 : 30;
  const overhead = (startup ?? 0) + idleSeconds;
  function capacity(credits: number) {
    const available = credits / 100 / rate - overhead;
    const single = available < minimum ? 0 : Math.floor(available / perPage);
    if (engine !== "chandra" || single < CHANDRA_PARALLEL_THRESHOLD) return single;
    return Math.max(CHANDRA_PARALLEL_THRESHOLD - 1, Math.floor((available - (CHANDRA_WORKERS - 1) * overhead) / perPage));
  }
  return {
    learned: learned !== null,
    duration: seconds / workers,
    active: seconds * rate,
    session: pages ? (seconds + workers * overhead) * rate : 0,
    capacity: creditCents === null ? null : capacity(creditCents),
    workers,
    idleSeconds,
    cpu,
    hasStartup: startup !== null,
    smallSample: ppm === null,
  };
}

export function usd(amount: number) {
  return amount > 0 && amount < 0.01 ? "<$0.01" : "$" + amount.toFixed(2);
}
