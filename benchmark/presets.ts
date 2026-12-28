import { estimate } from "../web/src/lib/cost";
import type { Engine } from "../web/src/lib/api";

const engines: Engine[] = ["lightOn", "surya", "chandra", "xiaomi", "unlimited", "oxr", "paddle", "indra", "ocria", "glm", "nanonets"];
for (const line of (await Bun.file(process.argv[2]).text()).trim().split("\n")) {
  const { suite, models }: { suite: string; models: Engine[] } = JSON.parse(line);
  const n = models.length;
  const cheapest = engines
    .filter((e) => estimate(e, n, null).hasStartup)
    .sort((a, b) => estimate(a, n, null).session - estimate(b, n, null).session)[0];
  for (const [preset, plan] of Object.entries({
    auto: models,
    fast: Array(n).fill("surya"),
    quality: Array(n).fill("chandra"),
    economy: Array(n).fill(cheapest),
  })) {
    const counts = Object.fromEntries([...new Set<Engine>(plan)].map((e) => [e, plan.filter((m) => m === e).length]));
    const usd = Object.entries(counts).reduce((sum, [engine, pages]) => sum + estimate(engine as Engine, pages, null).session, 0);
    console.log(JSON.stringify({ suite, preset, counts, usd: +usd.toFixed(5) }));
  }
}
