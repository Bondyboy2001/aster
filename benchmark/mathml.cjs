// LaTeX formulas (a JSON list) to MathML, or null for one that doesn't render. Treats them as data; nothing runs through TeX.
const katex = require("katex");
const list = JSON.parse(require("fs").readFileSync(0, "utf8"));
process.stdout.write(
  JSON.stringify(
    list.map((tex) => {
      try {
        if (tex.length > 4096) return null;
        return katex.renderToString(tex, { displayMode: true, output: "mathml", strict: "ignore", trust: false, maxSize: 25, maxExpand: 500 });
      } catch {
        return null;
      }
    }),
  ),
);
