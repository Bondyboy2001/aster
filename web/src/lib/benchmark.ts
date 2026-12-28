import type { Engine, OcrPage } from "./api";
import { parseRange } from "./view";

export const dimensions = ["math", "code", "text", "layout", "assets", "markdown"] as const;
export type Dimension = (typeof dimensions)[number];
export const defaults = { math: 30, code: 30, text: 15, layout: 10, assets: 10, markdown: 5 };
export const metricNames: Record<string, string> = {
  math: "Maths",
  code: "Code",
  text: "Text",
  layout: "Layout",
  assets: "Tables & figures",
  markdown: "Markdown",
  formula: "Formula similarity",
  render: "Rendered match",
  katex: "KaTeX valid",
  tokens: "Code tokens",
  syntax: "Syntax valid",
  indent: "Indentation",
  cer: "Character error",
  wer: "Word error",
  missing: "Missing words",
  extra: "Extra words",
  order: "Reading order",
  headings: "Heading levels",
  hierarchy: "Hierarchy",
  cells: "Exact cells",
  structure: "Table structure",
  crop: "Crop overlap",
  detection: "Figure count match",
};
export type Weights = Record<Dimension, number>;
export type Sample = { page: number; title: string; category: string; reference: string; origin: string; figure?: number[] };
export type Grade = { metrics: Record<string, number>; issues: string[] };
export type Reading = Pick<OcrPage, "page" | "ms" | "md" | "truncated"> &
  Partial<Grade> & { boxes?: OcrPage["boxes"]; review?: "accept" | "fix" };
export type Trial = {
  engine: Engine;
  trial: number;
  elapsed: number;
  started: string;
  warmup: number | null;
  retries: number;
  failed: number;
  pages: Reading[];
  error?: string;
};
export type Study = {
  samples: Sample[];
  trials: Trial[];
  cost?: Partial<Record<Engine, number>>;
  costNote?: string;
  doc?: string;
};
export type Entry = { sample: Sample; trial: Trial; reading: Reading };
const mean = (xs: number[]) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : NaN);
const median = (xs: number[]) => {
  xs.sort((a, b) => a - b);
  return xs.length ? (xs[Math.floor(xs.length / 2)] + xs[Math.floor((xs.length - 1) / 2)]) / 2 : NaN;
};
export const percent = (n: number) => (Number.isFinite(n) ? (100 * n).toFixed(1) + "%" : "—");
export const fixed = (n: number, places = 1) => (Number.isFinite(n) ? n.toFixed(places) : "—");
export const seconds = (n: number) => (Number.isFinite(n) ? n.toFixed(1) + "s" : "—");
export const flagged = (r: Reading) => (r.review ? r.review === "fix" : !!r.issues?.length);
const serious: Partial<Record<Dimension, string[]>> = {
  math: ["Changed mathematical identifier", "Changed sign, exponent or number", "Invalid LaTeX", "Missing equation"],
  code: ["Identifier changed", "Code token changed", "Syntax error", "Indentation or line breaks changed"],
  text: ["Repeated passage", "Missing text", "Extra text"],
  assets: ["Table cell mismatch", "Figure count"],
};
export function scores(rows: Reading[], weights: Weights) {
  const metrics: Record<string, number> = {};
  const graded = rows.filter((r) => r.metrics);
  let total = 0,
    denom = 0;
  for (const key of dimensions) {
    const values = graded.flatMap((r) => {
      const value = r.metrics?.[key];
      if (value == null) return [];
      if (!r.md || r.truncated) return [0];
      return [r.issues?.some((s) => serious[key]?.includes(s)) ? Math.min(value, 0.5) : value];
    });
    metrics[key] = mean(values);
    if (values.length) {
      total += metrics[key] * weights[key];
      denom += weights[key];
    }
  }
  return { metrics, score: total / denom };
}

export function summarize(trials: Trial[], samples: Sample[], weights: Weights, cost: Study["cost"]) {
  const refs = new Map(samples.map((s) => [s.page, s]));
  return [...new Set(trials.map((t) => t.engine))].map((engine) => {
    const runs = trials.filter((t) => t.engine === engine);
    const entries: Entry[] = runs.flatMap((trial) =>
      trial.pages.filter((p) => refs.has(p.page)).map((reading) => ({ trial, reading, sample: refs.get(reading.page)! })),
    );
    const rows = entries.map((e) => e.reading);
    const results = runs
      .map(
        (t) =>
          scores(
            t.pages.filter((p) => refs.has(p.page)),
            weights,
          ).score,
      )
      .filter(Number.isFinite);
    const avg = mean(results);
    const graded = rows.filter((p) => p.metrics);
    const reviewed = rows.filter((r) => r.review);
    const detail: Record<string, number> = {};
    for (const k of Object.keys(metricNames))
      detail[k] = mean(graded.flatMap((r) => (r.metrics?.[k] === undefined ? [] : [r.metrics[k]])));
    const durations = runs.map((t) => t.elapsed - (t.warmup || 0));
    const pages = runs.flatMap((t) => t.pages);
    return {
      engine,
      entries,
      runs,
      detail,
      ...scores(rows, weights),
      score: avg,
      spread: results.length > 1 ? Math.sqrt(mean(results.map((x) => (x - avg) ** 2))) : NaN,
      flagged: graded.filter(flagged).length / graded.length,
      reviewed: reviewed.length / rows.length,
      corrections: reviewed.filter((r) => r.review === "fix").length / reviewed.length,
      complete: rows.filter((r) => r.md && !r.truncated).length / rows.length,
      truncation: rows.filter((r) => r.truncated).length / rows.length,
      failed: rows.filter((r) => !r.md).length,
      median: median(rows.filter((r) => r.ms > 0).map((r) => r.ms / 1000)),
      warmup: runs[0].warmup ?? NaN,
      ppm: (60 * pages.filter((p) => p.md).length) / durations.reduce((a, b) => a + b, 0),
      retries: runs.reduce((a, b) => a + b.retries, 0) / pages.length,
      cost: cost?.[engine] ?? NaN,
    };
  });
}
export function ranges(input: string, limit: number, cap: number) {
  const result = new Set<number>();
  for (const piece of input.split(",")) {
    const span = parseRange(piece, limit);
    if (!span || span[1] - span[0] >= cap) return [];
    for (let p = span[0]; p <= span[1]; p++) result.add(p);
  }
  return result.size > cap ? [] : [...result];
}
export async function grade(pairs: { sample: Sample; reading: Reading }[]) {
  const grades: Grade[] = [];
  for (let i = 0; i < pairs.length; i += 100) {
    const body = pairs.slice(i, i + 100).map(({ sample, reading }) => ({
      sample,
      reading: { md: reading.md, truncated: reading.truncated, boxes: reading.boxes },
    }));
    const r = await fetch("/api/benchmark/grade", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const result = await r.json();
    if (!r.ok) throw new Error(result.message);
    grades.push(...result);
  }
  return grades;
}
