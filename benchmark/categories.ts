import { defaults, mean, scores, type Study } from "../web/src/lib/benchmark";
import { homedir } from "node:os";
import assert from "node:assert/strict";

const home = process.env.ASTER_HOME ?? homedir() + "/Library/Application Support/aster";
const { trials, samples }: Study = await Bun.file(home + "/benchmark/v2/study.json").json();
const replay = (await Bun.file(process.argv[2]).text())
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line));
const models = replay.find((row) => row.suite === "v2").models;
const route = new Set<number>(replay.find((row) => row.suite === "v2").route);
const runs = new Map(trials.map((t) => [t.engine + t.trial, t.pages]));
console.log("category,pages,chandraPages,lightOnPages,lightOn,surya,chandra,auto");
for (const category of new Set(samples.map((s) => s.category))) {
  const pages = samples.filter((s) => s.category === category).map((s) => s.page);
  const values = ["lightOn", "surya", "chandra", "auto"].map((engine) => {
    const grades = [1, 2, 3].map((pass) => {
      const selected = pages.map((n) => {
        const model = engine === "auto" ? (models?.[n - 1] ?? (route.has(n) ? "chandra" : "surya")) : engine;
        const page = runs.get(model + pass)![n - 1];
        assert.equal(page.page, n);
        return page;
      });
      return scores(selected, defaults).score;
    });
    return (100 * mean(grades)).toFixed(3);
  });
  console.log(
    [
      category,
      pages.length,
      pages.filter((n) => route.has(n)).length,
      pages.filter((n) => models?.[n - 1] === "lightOn").length,
      ...values,
    ].join(","),
  );
}
