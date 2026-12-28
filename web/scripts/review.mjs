import { chromium } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";

const home = process.env.ASTER_HOME ?? process.env.HOME + "/Library/Application Support/aster";
const browser = await chromium.launch({ channel: "chrome" });
try {
  const page = await browser.newPage();
  const bundle = execFileSync("bun", ["build", "web/src/lib/review.ts", "--target=browser"], { maxBuffer: 4e6 });
  for (const suite of ["v2", "published"]) {
    const folder = home + "/benchmark/" + suite;
    await page.route("**/*", (route) => {
      const path = new URL(route.request().url()).pathname;
      if (path === "/") return route.fulfill({ contentType: "text/html", body: "<html></html>" });
      if (path === "/review.js") return route.fulfill({ contentType: "text/javascript", body: bundle });
      if (path === "/source.pdf" || path === "/study.json") return route.fulfill({ path: folder + path });
      if (["/pdf.mjs", "/pdf.worker.min.mjs"].includes(path))
        return route.fulfill({ contentType: "text/javascript", path: resolve("web/node_modules/pdfjs-dist/build" + path) });
      return route.abort();
    });
    await page.goto("http://localhost/");
    const results = await page.evaluate(async (probe) => {
      const lib = await import("/pdf.mjs");
      lib.GlobalWorkerOptions.workerSrc = "/pdf.worker.min.mjs";
      const { source, better, embeddedProse, issues, joins, search, align } = await import("/review.js");
      // Reproduce the retired routing baseline only in offline studies.
      function numericTable(text) {
        return (
          text.split("\n").filter(
            (line) =>
              line
                .trim()
                .split(/\s{2,}/)
                .filter((cell) => /^[+−-]?\d/.test(cell)).length >= 3,
          ).length >= 3
        );
      }

      function historicalModel({ code, text }) {
        if (code || !text.trim() || (text.length > 1800 && /[=∫∑∂]/.test(text))) return "chandra";
        if (numericTable(text) || ((text.match(/=/g)?.length ?? 0) >= 4 && !/[∫⎡⎛]|\bFigure\b/i.test(text))) return "lightOn";
        return "surya";
      }
      const doc = await lib.getDocument({ url: "/source.pdf" }).promise;
      const study = await (await fetch("/study.json")).json();
      const runs = study.trials ?? study.rows.flatMap((r) => r.trials.map((t) => ({ ...t, engine: r.engine })));
      const start = performance.now();
      const refs = [];
      const route = [];
      for (let i = 1; i <= doc.numPages; i++) {
        const ref = await source(doc, i);
        refs.push(ref);
        if (ref.code || !ref.text.trim()) route.push(i);
      }
      const classifyMs = Math.round(performance.now() - start);
      const check = performance.now();
      const stats = {};
      const detected = [];
      const suggestions = [];
      const chandraRetries = { surya: [], lightOn: [] };
      const secondPass = [],
        accepted = [];
      for (const { engine, pages, trial } of runs) {
        const row = (stats[engine] ??= { reads: 0, flagged: 0, referenceFlags: 0, caught: 0, candidates: 0, knownSplits: 0 });
        for (const p of pages) {
          row.reads++;
          const reasons = issues({ page: p.page, md: p.md, truncated: p.truncated }, refs[p.page - 1]);
          const flagged = reasons.length > 0;
          if (flagged && study.trials && !probe) detected.push([engine, trial, p.page, reasons]);
          if (flagged) row.flagged++;
          if (probe && flagged && engine === "surya") {
            secondPass.push([trial, p.page]);
            const other = runs.find((r) => r.engine === "chandra" && r.trial === trial).pages[p.page - 1];
            const ref = refs[p.page - 1];
            if (better(other, issues(other, ref), issues(p, ref))) accepted.push([trial, p.page]);
          }
          if (probe && flagged && engine === "chandra") {
            for (const [model, attempts] of Object.entries(chandraRetries)) {
              const other = runs.find((r) => r.engine === model && r.trial === trial).pages[p.page - 1];
              attempts.push([trial, p.page, better(other, issues(other, refs[p.page - 1]), reasons)]);
            }
          }
          if (p.issues?.length) {
            row.referenceFlags++;
            if (flagged) row.caught++;
          }
        }
        if (study.rows) {
          const pairs = joins(pages);
          for (const p of pairs) align(p, refs[p.page - 1].indents, refs[p.page].indents);
          suggestions.push({ engine, trial, joins: Object.fromEntries(pairs.map((p) => [p.page, { indent: p.indent, columns: p.columns }])) });
          row.candidates += pairs.length;
          row.knownSplits += pairs.filter((p) => pages[p.page - 1].join !== null).length;
        }
      }
      const checkMs = Math.round(performance.now() - check);
      const clean = study.trials
        ? study.samples.flatMap(({ page, reference }) =>
            issues({ page, md: reference, truncated: false }, refs[page - 1]).map((reason) => ({ page, reason })),
          )
        : undefined;
      const before = performance.now();
      for (const t of runs) search(t.pages, "the");
      if (probe)
        return {
          chandraRetries,
          secondPass,
          accepted,
          native: refs.map(embeddedProse),
          models: refs.map(historicalModel),
          text: refs.map((ref) => ref.text),
        };
      return {
        clean,
        detected,
        suggestions,
        models: refs.map(historicalModel),
        route,
        classifyMs,
        checkMs,
        searchMs: Math.round(performance.now() - before),
        stats,
      };
    }, process.argv.includes("--probe"));
    console.log(JSON.stringify({ suite, ...results }));
    await page.unrouteAll();
  }
} finally {
  await browser.close();
}
