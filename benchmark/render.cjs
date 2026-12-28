// Process untrusted OCR as data with a restricted math grammar. Never run it through TeX.
const katex = require("katex");
const { mathjax } = require("mathjax-full/js/mathjax.js");
const { TeX } = require("mathjax-full/js/input/tex.js");
const { SVG } = require("mathjax-full/js/output/svg.js");
const { liteAdaptor } = require("mathjax-full/js/adaptors/liteAdaptor.js");
const { RegisterHTMLHandler } = require("mathjax-full/js/handlers/html.js");
const { Resvg } = require("@resvg/resvg-js");
require("mathjax-full/js/input/tex/ams/AmsConfiguration.js");
const adaptor = liteAdaptor();
RegisterHTMLHandler(adaptor);
const document = mathjax.document("", {
  InputJax: new TeX({ packages: ["base", "ams"], maxBuffer: 8192, maxMacros: 500 }),
  OutputJax: new SVG({ fontCache: "none" }),
});
function render(tex) {
  let valid = false;
  try {
    if (tex.length > 4096) return { valid };
    katex.renderToString(tex, { displayMode: true, strict: "ignore", trust: false, maxSize: 25, maxExpand: 500 });
    valid = true;
    if (process.argv.includes('--validate')) return { valid };
    if (/\\(?:def|newcommand|renewcommand|require|href|style|includegraphics|url)\b/.test(tex)) return { valid };
    const svg = adaptor.firstChild(document.convert(tex, { display: true }));
    const box = adaptor.getAttribute(svg, "viewBox")?.split(" ").map(Number);
    if (!box || !box.every(Number.isFinite) || box[2] <= 0 || box[3] <= 0) return { valid };
    const scale = Math.min(0.04, 1100 / box[2], 300 / box[3]);
    adaptor.setAttribute(svg, "width", String(Math.ceil(box[2] * scale)));
    adaptor.setAttribute(svg, "height", String(Math.ceil(box[3] * scale)));
    const xml = adaptor.outerHTML(svg).replaceAll("currentColor", "black");
    if (xml.includes("data-mjx-error")) return { valid };
    const png = new Resvg(xml, { background: "white", font: { loadSystemFonts: false } }).render().asPng();
    return { valid, png: png.toString("base64") };
  } catch {
    return { valid };
  }
}
const list = JSON.parse(require("fs").readFileSync(0, "utf8"));
process.stdout.write(JSON.stringify(list.map(render)));
