// Regenerates the trimmed, scoped pdf.js viewer stylesheet.
// Source: pdfjs-dist 6.3.289 web/pdf_viewer.css (pinned dependency). We flatten
// the CSS nesting exactly as Vite's lightningcss pipeline does (target safari17),
// then drop top-level rules whose selector list only targets pdf.js viewer
// components this app never instantiates (annotation editors, sidebar/views
// manager, dialogs, signature UI, XFA forms, full-viewer chrome). Anything else
// is kept: :root variables, .pdfViewer/.page/.canvasWrapper/.textLayer (incl.
// spans, ::selection, endOfContent), .annotationLayer (read-only annotations),
// print/forced-colors/prefers-* media groups.
//
// usage: node web/scripts/gen-pdfjs-css.mjs [--report | --write]
// Needs lightningcss, which Vite already brings into web/node_modules.
import { createRequire } from "node:module";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { join } from "node:path";

const here = new URL(".", import.meta.url).pathname; // web/scripts/
const web = join(here, "..");
const require = createRequire(join(web, "package.json"));
const lightningcss = require("lightningcss");

const SRC = join(web, "node_modules/pdfjs-dist/web/pdf_viewer.css");
const IMG_DIR = join(web, "node_modules/pdfjs-dist/web/images");
const OUT = join(web, "src/lib/pdfjs-viewer.css");
const WRITE = process.argv.includes("--write");
const REPORT = process.argv.includes("--report");

// Class/id names that only exist in pdf.js viewer components this app never
// creates: annotation editor layer + editor toolbars/dialogs, the sidebar
// (viewsManager, thumbnails/outline/attachments/layers trees), signature and
// drawing dialogs, XFA forms, and the pdf.js full-viewer app chrome.
const DEAD = [
  // full-viewer chrome
  "outerContainer", "viewerContainer", "loadingBar", "sidebar", "treeView", "newBadge",
  "viewsManager", "sidebarResizer", "thumbnailsView", "attachmentsView", "outlinesView", "layersView",
  // pdf.js dialogs and message bars
  "dialog", "messageBar", "primaryButton", "secondaryButton", "editorUndoBar",
  // annotation editor (AnnotationEditorType.DISABLE in PdfPane.svelte)
  "annotationEditor", "editorCommentsSidebar", "editorSignatureParamsToolbar", "editorParamsToolbar",
  "editorToolbar", "editToolbar", "editorAnnotation", "highlightParamsToolbar", "altText", "colorPicker",
  "freeTextEditor", "inkEditor", "stampEditor", "signatureEditor", "highlightEditor", "editDescription",
  "resizer", "data-editor-rotation", "toggle-button", "popupMenu", "hasPopupMenu",
  // comment manager (not passed to the viewer)
  "commentPopup", "commentManager", "sidebarCommentText", "annotationCommentButton",
  // editor-only text-layer state (added by AnnotationEditorUIManager.enableTextSelection)
  "highlighting",
  // signature UI
  "signatureDialog", "addSignature", "editSignature",
  // XFA forms (isPureXfa pages are never OCR'd by this app)
  "xfa",
  // presentation mode / spread / scroll modes the single-page viewer never enters
  "pdfPresentationMode", "copyAll", "scrollHorizontal", "scrollWrapped", "singlePageView", "dummyPage", "spread",
  // edge: "basicColorPicker" does not contain lowercase "colorPicker"
  "basicColorPicker",
];
const DEAD_RE = new RegExp(DEAD.map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"));

function topBlocks(css) {
  const blocks = [];
  let start = 0;
  let depth = 0;
  let i = 0;
  const n = css.length;
  while (i < n) {
    const c = css[i];
    if (c === "{") depth++;
    else if (c === "}") {
      depth--;
      if (depth === 0) {
        blocks.push(css.slice(start, i + 1));
        start = i + 1;
      }
    }
    i++;
  }
  if (css.slice(start).trim()) blocks.push(css.slice(start));
  return blocks;
}
function splitSelectors(sel) {
  const out = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < sel.length; i++) {
    const c = sel[i];
    if (c === "(" || c === "[") depth++;
    else if (c === ")" || c === "]") depth--;
    else if (c === "," && depth === 0) {
      out.push(sel.slice(start, i));
      start = i + 1;
    }
  }
  out.push(sel.slice(start));
  return out.map((s) => s.trim()).filter(Boolean);
}
function blockHead(block) {
  return block.slice(0, block.indexOf("{")).trim();
}
function blockBody(block) {
  return block.slice(block.indexOf("{") + 1, block.lastIndexOf("}"));
}
const GROUP_RE = /^@(media|supports|container)\b/;

let dropped = [];
let kept = [];
function filterBlocks(css) {
  const out = [];
  for (const block of topBlocks(css)) {
    if (!block.trim()) continue;
    const head = blockHead(block);
    if (GROUP_RE.test(head)) {
      const inner = filterBlocks(blockBody(block));
      if (inner.length) out.push(`${head}{${inner.join("\n")}}`);
      else dropped.push(`${head}{…}`);
      continue;
    }
    if (head.startsWith("@")) {
      out.push(block);
      kept.push(head);
      continue;
    }
    const selectors = splitSelectors(head);
    const live = selectors.filter((s) => !DEAD_RE.test(s));
    if (!live.length) {
      dropped.push(head);
      continue;
    }
    kept.push(live.join(", "));
    out.push(`${live.join(", ")}{${blockBody(block)}}`);
  }
  return out;
}

function referencedVars(css) {
  const names = new Set();
  const re = /var\(\s*(--[\w-]+)/g;
  let m;
  while ((m = re.exec(css))) names.add(m[1]);
  return names;
}
function customDecls(css) {
  const out = [];
  const re = /--[\w-]+\s*:/g;
  let m;
  while ((m = re.exec(css))) {
    const name = m[0].slice(0, -1).trim();
    let i = m.index + m[0].length;
    let depth = 0;
    let quote = null;
    for (; i < css.length; i++) {
      const c = css[i];
      if (quote) {
        if (c === quote && css[i - 1] !== "\\") quote = null;
      } else if (c === '"' || c === "'") quote = c;
      else if (c === "(") depth++;
      else if (c === ")") depth--;
      else if (c === ";" && depth === 0) break;
    }
    out.push({ name, start: m.index, end: i + 1 });
  }
  return out;
}
function pruneRootVars(css) {
  for (let round = 0; round < 12; round++) {
    const refs = referencedVars(css);
    let removed = 0;
    const walk = (text) =>
      topBlocks(text)
        .map((block) => {
          if (!block.trim()) return block;
          const head = blockHead(block);
          if (GROUP_RE.test(head)) return `${head}{${walk(blockBody(block))}}`;
          if (head.startsWith("@")) return block;
          if (!splitSelectors(head).includes(":root")) return block;
          let body = blockBody(block);
          const decls = customDecls(body).reverse();
          for (const d of decls) {
            if (!refs.has(d.name)) {
              body = body.slice(0, d.start) + body.slice(d.end);
              removed++;
            }
          }
          return `${head}{${body}}`;
        })
        .join("\n");
    css = walk(css);
    if (!removed) break;
  }
  return css;
}

const MIME = { ".gif": "image/gif", ".svg": "image/svg+xml", ".png": "image/png" };
function inlineImages(css) {
  const inlined = new Set();
  const missing = new Set();
  const out = css.replace(/url\((["']?)(images\/[^)"']+)\1\)/g, (m, q, rel) => {
    const file = join(IMG_DIR, rel.replace(/^images\//, ""));
    if (!existsSync(file)) {
      missing.add(rel);
      return m;
    }
    const buf = readFileSync(file);
    const ext = rel.slice(rel.lastIndexOf("."));
    inlined.add(rel);
    return `url("data:${MIME[ext] ?? "application/octet-stream"};base64,${buf.toString("base64")}")`;
  });
  return { css: out, inlined, missing };
}

const source = readFileSync(SRC);
const targets = { safari: (17 << 16) | (0 << 8) };
const flat = lightningcss.transform({ filename: "pdf_viewer.css", code: source, minify: false, targets }).code.toString();
const filtered = filterBlocks(flat).join("\n");
const pruned = pruneRootVars(filtered);
const { css: withImages, inlined, missing } = inlineImages(pruned);
const min = lightningcss.transform({ filename: "pdf_viewer.css", code: Buffer.from(withImages), minify: true, targets }).code.toString();
const gz = gzipSync(Buffer.from(min), { level: 9 }).length;

if (REPORT) {
  console.log(`source            ${source.length} B`);
  console.log(`flat (nesting)    ${flat.length} B`);
  console.log(`filtered          ${filtered.length} B`);
  console.log(`minus dead root vars ${pruned.length} B`);
  console.log(`minified subset   ${min.length} B   gz ${gz} B`);
  console.log(`original injected 224972 B  gz 40682 B`);
  console.log(`kept top-level rules ${kept.length}, dropped ${dropped.length}`);
  console.log(`inlined images: ${[...inlined].join(", ") || "none"}`);
  console.log(`missing images: ${[...missing].join(", ") || "none"}`);
  console.log("\ndropped selectors:");
  for (const d of dropped) console.log("  - " + d.slice(0, 160).replace(/\n/g, " "));
  console.log("\nkept rule heads (first 300):");
  for (const k of kept.slice(0, 300)) console.log("  + " + k.slice(0, 160).replace(/\n/g, " "));
}
if (WRITE) {
  writeFileSync(OUT, min + "\n");
  console.log(`wrote ${OUT} (${min.length} B, gz ${gz} B)`);
}
