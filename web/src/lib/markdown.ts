// A page's markdown as HTML: markdown-it (tables included) with KaTeX for
// `$…$` and `$$…$$`, figures resolved against the page's folder on the
// server, and only plain table markup let through from raw HTML. Each
// top-level block carries its first line in the markdown as `data-line`, and
// blocks that came from a box on the page carry it as `data-box`.
import { layoutPreview } from "./layoutPreview";
import katex from "katex";
import markdownIt, { type MarkdownIt, type StateBlock, type StateCore, type StateInline } from "markdown-it";
import type { BlockBox } from "./api";
import { decoder, encodeSingle, getWasm } from "./review-wasm";

/** A block's first line in the model's raw reply: `![label](x1,y1,x2,y2) text`
 *  (as `parse_header` in src/ocr/post.rs reads it). */
const GROUNDING = /^!\[([a-z_+]+)\]\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,\s*\d+\s*\)[ \t]?/;
/** Raw blocks the finished page leaves out (figures come back as images; the
 *  labels post.rs drops or crops). */
const UNSHOWN = new Set(["page_number", "image"]);

/** The model's raw reply as it streams, readable: each block's label and box
 *  taken off, page numbers and figure descriptions left out. */
export function streamingText(raw: string): string {
  if (!raw) return "";
  const preview = layoutPreview(raw);
  if (preview !== undefined) return preview;
  const out: string[] = [];
  let hidden = false;
  for (const line of raw.split("\n")) {
    const m = GROUNDING.exec(line);
    if (m) {
      hidden = UNSHOWN.has(m[1]);
      if (!hidden) out.push(line.slice(m[0].length));
    } else if (!hidden) out.push(line);
  }
  return out.join("\n");
}

/** A figure's markdown as the server writes it; its alt may hold escaped `\]`. */
const FIGURE = /!\[(?:[^\]\\\n]|\\.)*\]\((fig\d+\.png)\)/g;

/** `md` with its figures pointing at `figBase`; left alone while the page has
 *  no folder yet (it is still streaming). */
export function withFigures(md: string, figBase: string | null): string {
  if (!figBase) return md;
  const base = figBase.endsWith("/") ? figBase : `${figBase}/`;
  return md.replace(FIGURE, (whole, name: string) => whole.slice(0, whole.length - name.length - 1) + base + name + ")");
}

/** Pages as one markdown text, in page order, a blank line apart as in a
 *  saved note (`note_text` in src/save.rs); figures point at
 *  `resolve(figBase)`. */
export function joinPages(pages: Iterable<readonly [number, { md: string; figBase: string | null }]>, resolve: (figBase: string) => string): string {
  let text = "";
  for (const [, p] of [...pages].sort(([a], [b]) => a - b)) {
    const md = withFigures(p.md, p.figBase && resolve(p.figBase)).trim();
    if (md) text += `${md}\n\n`;
  }
  return text ? `${text.trimEnd()}\n` : "";
}

/** Formulas already drawn, by mode and source: a streaming page is drawn
 *  again every frame, and its earlier maths doesn't change. The oldest go
 *  first past `DRAWN_MAX`. */
const drawn = new Map<string, string>();
const DRAWN_MAX = 2000;
function tex(src: string, displayMode: boolean): string {
  const key = (displayMode ? "$$" : "$") + src;
  let html = drawn.get(key);
  if (html === undefined) {
    html = katex.renderToString(src, { displayMode, throwOnError: false, output: "htmlAndMathml", strict: "ignore" });
    if (drawn.size >= DRAWN_MAX) drawn.delete(drawn.keys().next().value!);
    drawn.set(key, html);
  }
  return html;
}

/** `$…$` inline. A `$` escaped as `\$` is text; `$$` is left to the block rule
 *  or, inline, read as display maths. */
function mathInline(state: StateInline, silent: boolean): boolean {
  const src = state.src;
  const start = state.pos;
  if (src[start] !== "$") return false;
  const display = src[start + 1] === "$";
  const open = display ? 2 : 1;
  // `$ 5` with a space after it is a dollar, not maths.
  if (!display && /\s/.test(src[start + 1] ?? " ")) return false;
  let end = start + open;
  for (;;) {
    end = src.indexOf(display ? "$$" : "$", end);
    if (end < 0) return false;
    let slashes = 0;
    for (let i = end - 1; i >= 0 && src[i] === "\\"; i--) slashes++;
    if (slashes % 2 === 0) break;
    end++;
  }
  const body = src.slice(start + open, end);
  if (!body.trim() || (!display && /\s$/.test(body))) return false;
  if (!silent) {
    const token = state.push(display ? "math_display_inline" : "math_inline", "", 0);
    token.content = body;
  }
  state.pos = end + open;
  return true;
}

/** `$$` on its own line, up to the closing `$$` (which may end a line of maths). */
function mathBlock(state: StateBlock, startLine: number, endLine: number, silent: boolean): boolean {
  let pos = state.bMarks[startLine] + state.tShift[startLine];
  let max = state.eMarks[startLine];
  if (pos + 2 > max || state.src.slice(pos, pos + 2) !== "$$") return false;
  pos += 2;
  let first = state.src.slice(pos, max);
  let found = false;
  let last = "";
  if (first.trim().endsWith("$$")) {
    first = first.trim().slice(0, -2);
    found = true;
  }
  if (silent) return true;
  let next = startLine;
  while (!found) {
    next++;
    if (next >= endLine) break;
    pos = state.bMarks[next] + state.tShift[next];
    max = state.eMarks[next];
    if (pos < max && state.tShift[next] < state.blkIndent) break;
    const line = state.src.slice(pos, max);
    if (line.trim().endsWith("$$")) {
      last = line.trim().slice(0, -2);
      found = true;
    }
  }
  // Unclosed (still streaming): keep it as text until it closes.
  if (!found) return false;
  state.line = next + 1;
  const token = state.push("math_block", "math", 0);
  token.block = true;
  token.content = (first.trim() ? first + "\n" : "") + state.getLines(startLine + 1, next, state.tShift[startLine], true) + (last.trim() ? last : "");
  token.map = [startLine, state.line];
  return true;
}

/** Raw HTML is let through only as plain table markup (complex tables the
 *  server keeps as HTML); anything else shows as text. */
const ALLOWED = new Set(["table", "thead", "tbody", "tfoot", "tr", "th", "td", "br", "sup", "sub", "b", "i", "em", "strong"]);
const WASM_UNCHANGED = 0xfffffffe;
const WASM_FALLBACK = 0xffffffff;

function safeHtmlJs(html: string): string {
  return html.replace(/<\/?([a-zA-Z][a-zA-Z0-9]*)\b([^<>]*)>|[<>&]/g, (whole, tag: string | undefined, attrs: string | undefined) => {
    if (!tag) return whole === "<" ? "&lt;" : whole === ">" ? "&gt;" : "&amp;";
    const name = tag.toLowerCase();
    if (!ALLOWED.has(name)) return whole.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    if (whole.startsWith("</")) return `</${name}>`;
    // Only spans survive, as plain numbers.
    const kept = [...(attrs ?? "").matchAll(/\b(colspan|rowspan)\s*=\s*["']?(\d{1,3})["']?/gi)].map((m) => ` ${m[1].toLowerCase()}="${m[2]}"`).join("");
    return `<${name}${kept}>`;
  });
}

export function safeHtml(html: string, compiled = true): string {
  if (!html) return "";
  if (html.indexOf("<") < 0 && html.indexOf(">") < 0 && html.indexOf("&") < 0) return html;
  const w = compiled ? getWasm() : null;
  if (w && html.length >= 64) {
    const written = encodeSingle(w, html);
    if (written >= 0) {
      const res = w.safe_html(written) >>> 0;
      if (res === WASM_UNCHANGED) return html;
      if (res !== WASM_FALLBACK) return decoder.decode(new Uint8Array(w.memory.buffer, w.out_ptr(), res));
    }
  }
  return safeHtmlJs(html);
}

function boxes(state: StateCore) {
  const list = (state.env as { boxes?: BlockBox[] } | undefined)?.boxes ?? [];
  for (const token of state.tokens) {
    if (token.level !== 0 || token.nesting === -1 || !token.map) continue;
    const line = token.map[0];
    token.attrSet("data-line", String(line));
    const hit = list.find((b) => b.line <= line && line < b.end);
    if (hit) token.attrSet("data-box", hit.box.join(","));
  }
}

const blockAttrs = (line: string | number | null, box: string | number | null) =>
  (line !== null ? ` data-line="${String(line).replace(/\D/g, "")}"` : "") + (box ? ` data-box="${String(box).replace(/[^\d,]/g, "")}"` : "");

function create(): MarkdownIt {
  const md = markdownIt({ html: true, linkify: false, typographer: false });
  md.core.ruler.push("boxes", boxes);
  md.inline.ruler.after("escape", "math_inline", mathInline);
  md.block.ruler.after("blockquote", "math_block", mathBlock, { alt: ["paragraph", "reference", "blockquote", "list"] });
  md.renderer.rules.math_inline = (tokens, i) => tex(tokens[i].content, false);
  md.renderer.rules.math_display_inline = (tokens, i) => `<span class="math-display">${tex(tokens[i].content, true)}</span>`;
  md.renderer.rules.math_block = (tokens, i) =>
    `<div class="math-display"${blockAttrs(tokens[i].attrGet("data-line"), tokens[i].attrGet("data-box"))}>${tex(tokens[i].content, true)}</div>\n`;
  md.renderer.rules.html_block = (tokens, i) => safeHtml(tokens[i].content);
  md.renderer.rules.html_inline = (tokens, i) => safeHtml(tokens[i].content);
  // Links open outside the app.
  const link = md.renderer.rules.link_open ?? ((tokens, i, options, _env, self) => self.renderToken(tokens, i, options));
  md.renderer.rules.link_open = (tokens, i, options, env, self) => {
    tokens[i].attrSet("target", "_blank");
    tokens[i].attrSet("rel", "noopener noreferrer");
    return link(tokens, i, options, env, self);
  };
  return md;
}

/** Index right after the last blank line in `md` that sits outside fenced code,
 *  `$$` display maths, and HTML `<table>` blocks. Everything before it is
 *  settled while streaming and doesn't need to be re-parsed on later chunks. */
export function streamingSplit(md: string): number {
  let inFence = false;
  let inMath = false;
  let tableDepth = 0;
  let split = 0;
  let pos = 0;
  const len = md.length;
  while (pos <= len) {
    const nl = md.indexOf("\n", pos);
    const end = nl < 0 ? len : nl;
    const next = end + 1;
    const t = md.slice(pos, end).trim();
    if (!inMath && (t.startsWith("```") || t.startsWith("~~~"))) {
      inFence = !inFence;
    } else if (!inFence && t.startsWith("$$")) {
      const rest = t.slice(2).trim();
      if (inMath || !rest.endsWith("$$")) inMath = !inMath;
    } else if (!inFence && !inMath) {
      if (t.includes("<")) {
        const lower = t.toLowerCase();
        let i = 0;
        while ((i = lower.indexOf("<table", i)) >= 0) {
          tableDepth++;
          i += 6;
        }
        i = 0;
        while ((i = lower.indexOf("</table>", i)) >= 0) {
          tableDepth = Math.max(0, tableDepth - 1);
          i += 8;
        }
      }
      if (t === "" && tableDepth === 0 && next <= len) {
        split = next;
      }
    }
    if (nl < 0) break;
    pos = next;
  }
  return split;
}

let parser: MarkdownIt | null = null;
const renderedPages = new Map<string, string>();
const PAGES_MAX = 64;

/** A page's markdown as HTML; `boxes` say where its blocks are on the page. */
export function renderPage(md: string, figBase: string | null, boxes?: readonly BlockBox[], cache = true): string {
  parser ??= create();
  if (!cache) return parser.render(withFigures(md, figBase), { boxes });
  const bkey = boxes?.length ? boxes.map((b) => `${b.line}:${b.end}:${b.box.join(",")}`).join(";") : "";
  const key = `${figBase ?? ""}\0${bkey}\0${md}`;
  let html = renderedPages.get(key);
  if (html !== undefined) {
    // Refresh LRU order.
    renderedPages.delete(key);
    renderedPages.set(key, html);
    return html;
  }
  html = parser.render(withFigures(md, figBase), { boxes });
  if (renderedPages.size >= PAGES_MAX) renderedPages.delete(renderedPages.keys().next().value!);
  renderedPages.set(key, html);
  return html;
}
