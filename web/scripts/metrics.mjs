// Verify every glyph in the production KaTeX transform against its installed source.
import { loadConfigFromFile } from "vite";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
const root = fileURLToPath(new URL("../", import.meta.url));
const { config } = await loadConfigFromFile({ command: "build", mode: "production" }, root + "vite.config.ts", root);
const plugin = config.plugins.flat().find((p) => p.name === "katex-metrics");
const path = root + "node_modules/katex/dist/katex.mjs";
const code = await readFile(path, "utf8");
const metrics = code.match(/^var fontMetricsData = (\{[\s\S]*?^\});/m);
assert.ok(metrics);
const original = JSON.parse(metrics[1]);
const packed = plugin.transform(metrics[0], path);
assert.notEqual(packed, metrics[0]);
const { fontMetricsData } = await import(
  "data:text/javascript;base64," + Buffer.from(packed + "\nexport { fontMetricsData };").toString("base64")
);
assert.deepEqual(fontMetricsData, original);
console.log(
  JSON.stringify({
    fonts: Object.keys(original).length,
    glyphs: Object.values(original).reduce((n, chars) => n + Object.keys(chars).length, 0),
    equal: true,
  }),
);
