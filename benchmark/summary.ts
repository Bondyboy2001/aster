// Use the same weighting and penalties as the leaderboard.
import { defaults, summarize, type Study } from "../web/src/lib/benchmark";

const folder = (process.env.ASTER_HOME ?? process.env.HOME + "/Library/Application Support/aster") + "/benchmark/v2";
const study: Study = await Bun.file(folder + "/study.json").json();
const records = summarize(study.trials, study.samples, defaults, study.cost).sort((a, b) => b.score - a.score);
const pct = (v: number) => (Number.isFinite(v) ? (100 * v).toFixed(2) : "");
const lines = [
  "engine,score,sd,math,code,text,layout,tables_and_figures,markdown,review_percent,failed,truncated,retries,median_s,first_warmup_s,pages_per_min,usd_per_1000",
];
for (const r of records) {
  lines.push(
    [
      r.engine,
      pct(r.score),
      pct(r.spread),
      ...Object.keys(defaults).map((k) => pct(r.metrics[k])),
      pct(r.flagged),
      r.failed,
      r.entries.filter((e) => e.reading.truncated).length,
      r.runs.reduce((a, t) => a + t.retries, 0),
      r.median.toFixed(2),
      r.warmup.toFixed(2),
      r.ppm.toFixed(2),
      Number.isFinite(r.cost) ? r.cost.toFixed(3) : "",
    ].join(","),
  );
}
console.log(lines.join("\n"));
await Bun.write(folder + "/summary.csv", lines.join("\n") + "\n");
