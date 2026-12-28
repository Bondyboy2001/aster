import type { PDFDocumentProxy } from "pdfjs-dist";
import katex from "katex";
import { decoder, encoder, encodePair, getWasm, reviewReady } from "./review-wasm";

export { reviewReady };

export type TextPage = { page: number; md: string; truncated: boolean };
export type Chapter = { page: number; title: string };
export type Region = [number, number, number, number];

export function search(pages: TextPage[], query: string) {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  return pages.flatMap(({ page, md }) => {
    const at = md.toLowerCase().indexOf(needle);
    return at < 0
      ? []
      : [
          {
            page,
            before: md.slice(Math.max(0, at - 42), at),
            match: md.slice(at, at + needle.length),
            after: md.slice(at + needle.length, at + needle.length + 80),
          },
        ];
  });
}

export async function source(doc: PDFDocumentProxy, n: number) {
  const page = await doc.getPage(n);
  const { items, styles } = await page.getTextContent();
  const columns = new Map<string, number | null>();
  let margin = Infinity;
  const layout = new Map<string, { x: number; height: number } | null>();
  let text = "",
    mono = 0;
  for (const item of items) {
    if (!("str" in item)) continue;
    const key = item.str.trim().replace(/\s+/g, " ");
    if (key) layout.set(key, layout.has(key) ? null : { x: item.transform[4], height: item.height });
    text += item.str + (item.hasEOL ? "\n" : " ");
    if (/mono|courier|cmtt|sftt/i.test(styles[item.fontName]?.fontFamily ?? "") && key && item.width > 0) {
      mono += item.str.trim().length;
      const width = item.width / item.str.length;
      const x = item.transform[4] / width + item.str.length - item.str.trimStart().length;
      margin = Math.min(margin, x);
      const id = key.replace(/\s/g, "");
      columns.set(id, columns.has(id) ? null : x);
    }
  }
  const code = mono >= 40 || /^\s*(?:>>>|def\s+\w+\(|class\s+\w+[:(]|#include |fn\s+\w+\(|function\s+\w+\()/m.test(text);
  const indents = new Map<string, number>();
  for (const [id, x] of columns) {
    if (x === null) continue;
    const offset = x - margin;
    if (offset <= 48 && Math.abs(offset - Math.round(offset)) < 0.2) indents.set(id, Math.round(offset));
  }
  return { text, code, mono, layout, indents };
}

function compareText(reference: string, md: string, flags: string[]) {
  const w = getWasm();
  const length = reference.length + md.length;
  if (!w || /[^\x00-\x7f]/.test(reference) || /[^\x00-\x7f]|\x0b/.test(md)) return false;
  const ptr = w.reserve(length);
  if (!ptr) return false;
  const buffer = new Uint8Array(w.memory.buffer, ptr, length);
  encoder.encodeInto(reference, buffer);
  encoder.encodeInto(md, buffer.subarray(reference.length));
  const start = w.compare(reference.length, length);
  if (!start) return false;
  const out = new Uint32Array(w.memory.buffer, start, 12);
  pushCompareFlags(out, flags, (s, e) => reference.slice(s, e).toLowerCase());
  return true;
}

function pushCompareFlags(out: Uint32Array, flags: string[], identAt: (s: number, e: number) => string) {
  if (out[0]) flags.push("Repeated line");
  if (out[1] >= 15) {
    if (out[2] > out[1] * 0.2) flags.push(`${Math.round((100 * out[2]) / out[1])}% of longer PDF words unmatched`);
    const identifiers = [];
    for (let i = 0; i < out[3]; i++) identifiers.push(identAt(out[4 + 2 * i], out[5 + 2 * i]));
    if (identifiers.length) flags.push("Check identifiers · " + identifiers.join(", "));
  }
}

function scanTable(text: string): boolean | undefined {
  const w = getWasm();
  if (!w) return;
  const ptr = w.reserve(text.length);
  if (!ptr) return;
  const buffer = new Uint8Array(w.memory.buffer, ptr, text.length);
  const { written, read } = encoder.encodeInto(text, buffer);
  if (written !== text.length || read !== text.length) return;
  const res = w.numeric(written);
  return res < 0 ? undefined : res === 1;
}

export function numericTable(text: string) {
  const result = text.length >= 256 ? scanTable(text) : undefined;
  if (result !== undefined) return result;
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

export function better(candidate: TextPage, after: string[], before: string[]) {
  return !candidate.truncated && !!candidate.md.trim() && after.length < before.length;
}

function words(s: string) {
  return (
    s
      .normalize("NFKC")
      .toLowerCase()
      .match(/[\p{L}\p{N}_]+/gu) ?? []
  );
}

export function compareWords(reference: string, md: string, flags: string[], compiled = true) {
  const text = reference.replace(/-\s*\n/g, "");
  if (compiled && text.length + md.length >= 512 && compareText(text, md, flags)) return;
  const lines = md
    .split("\n")
    .map((s) => s.trim())
    .filter((s) => s.length > 80);
  if (lines.length !== new Set(lines).size) flags.push("Repeated line");
  const ref = words(text).filter((w) => w.length >= 4);
  if (ref.length >= 15) {
    const found = new Set(words(md));
    const missing = ref.filter((w) => !found.has(w));
    if (missing.length > ref.length * 0.2) flags.push(`${Math.round((100 * missing.length) / ref.length)}% of longer PDF words unmatched`);
    const identifiers = missing.filter((w) => /^[a-z]+_\w+$/i.test(w));
    if (identifiers.length) flags.push("Check identifiers · " + identifiers.slice(0, 4).join(", "));
  }
}

function layoutFontWarning(prose: string, reference: Awaited<ReturnType<typeof source>>, flags: string[]) {
  const text = reference.text;
  if (!text.trim()) return;
  const first = text.split("\n", 1)[0].trim().replace(/\s+/g, " ");
  const title = reference.layout.get(first);
  if (title && /\p{L}{3}/u.test(first) && reference.layout.size >= 6) {
    const levels = Array.from(prose.matchAll(/^(#{1,6})\s+\S/gm), (m) => m[1].length);
    const rows = [...reference.layout.entries()].filter(([s, row]) => row && /\p{L}{3}/u.test(s));
    const body = rows
      .filter(([s]) => s.length > 25)
      .map(([, row]) => row!.height)
      .sort((a, b) => a - b);
    const height = body[Math.floor(body.length / 2)];
    if (title.height > height * 1.15) {
      const sub = rows.filter(
        ([s, r]) => r!.height > height * 1.06 && r!.height < title.height * 0.96 && s.length < 90 && Math.abs(r!.x - title.x) < 4,
      );
      if (sub.length && (levels.length < sub.length + 1 || levels.slice(1).some((level) => level <= levels[0])))
        flags.push("Check title and subheadings against PDF font sizes");
    }
  }
}

function layoutWarnings(prose: string, reference: Awaited<ReturnType<typeof source>>, flags: string[]) {
  const text = reference.text;
  if (!text.trim()) {
    const levels = Array.from(prose.matchAll(/^(#{1,6})\s+\S/gm), (m) => m[1].length);
    if (levels.length >= 2 && levels.every((n) => n === levels[0]) && /^#+\s+\p{L}+\s+\d+[.:]/mu.test(prose))
      flags.push("Numbered title and sections have the same heading level");
    if (
      (/(:=|←)/.test(prose) && /\b(while|for|if|return|then|else)\b/i.test(prose)) ||
      /\bwhile\b.{1,100}\bdo\b.{0,100}\bif\b.{1,100}\bthen\b/i.test(prose)
    )
      flags.push("Possible unfenced pseudocode");
    return;
  }
  layoutFontWarning(prose, reference, flags);
  if (/^\s*(?:figure|fig\.?)\s*\d+[.:\s]/im.test(text) && !/!\[[^\]]*\]\([^)]+\)|<img\b/i.test(prose))
    flags.push("Figure caption without an image");
  if (
    !reference.code &&
    /[∫∑]/.test(text) &&
    (!prose.includes("=") || !/[∑∫]|\\(?:sum|int)\b/.test(prose) || /^\s*=/m.test(text)) &&
    (text.replace(/\u0338\s*=/g, "").match(/=/g)?.length ?? 0) > (prose.match(/=/g)?.length ?? 0)
  )
    flags.push("Fewer equation steps than the PDF");
  if (/<table\b|^\s*\|.+\|/im.test(prose)) {
    const cells = text
      .split("\n")
      .map((s) => s.trim().split(/\s{2,}/))
      .filter((row) => row.length >= 2 && row.filter((c) => /^[-+]?\d/.test(c)).length >= 2);
    if (cells.length >= 3) {
      const widths = new Set(cells.map((row) => row.length));
      const rows = prose
        .split("\n")
        .filter((row) => /^\s*\|/.test(row))
        .map((row) =>
          row
            .trim()
            .replace(/^\||\|$/g, "")
            .split("|"),
        );
      if (widths.size === 1 && rows.length && rows.every((row) => row.length !== cells[0].length))
        flags.push("Table column count differs from PDF");
      if (
        /<th\b[^>]*\bcolspan=["']?[2-9]/i.test(prose) &&
        widths.size === 1 &&
        text.split("\n").some((line) => line.trim().split(/\s{2,}/).length === cells[0].length && !/\d/.test(line))
      )
        flags.push("Check merged table headers against PDF columns");
      const observed = new Set(
        prose
          .replace(/<[^>]+>/g, " ")
          .split(/[|\s]+/)
          .map((c) => c.replaceAll("−", "-")),
      );
      if (cells.flat().some((c) => /^[+-]?\d+(?:\.\d+)?%?$/.test(c) && !observed.has(c))) flags.push("Check numeric table cells against PDF");
    }
  }
}

export function issues(page: TextPage, reference: Awaited<ReturnType<typeof source>>, compiled = true) {
  const flags: string[] = [];
  const md = page.md;
  if (page.truncated) flags.push("Cut short");
  if (!md.trim()) flags.push("Empty output");

  const w = compiled ? getWasm() : null;
  let scan: Uint32Array | null = null;
  if (w && reference.text.length + md.length >= 64) {
    const pair = encodePair(w, reference.text, md);
    if (pair) {
      const start = w.scan_issues(pair.lenA, pair.total, reference.code ? 1 : 0);
      if (start) scan = new Uint32Array(w.memory.buffer, start, 12);
    }
  }

  const f = scan ? scan[0] : 0;
  const fenceHeadingOk = scan !== null && (f & (1 << 20)) !== 0;
  const unclosedFence = fenceHeadingOk ? (f & (1 << 0)) !== 0 : (md.match(/^\s*```/gm)?.length ?? 0) % 2 === 1;
  if (unclosedFence) flags.push("Unclosed code fence");

  const prose = scan !== null && (f & (1 << 18)) !== 0 ? md : md.replace(/```[\s\S]*?```/g, "");
  const unmatchedDollar = scan !== null ? (f & (1 << 1)) !== 0 : (prose.match(/(?<!\\)\$/g)?.length ?? 0) % 2 === 1;
  if (unmatchedDollar) flags.push("Unmatched $");

  if (scan === null || (f & (1 << 19)) !== 0) {
    for (const match of prose.matchAll(/\$\$([\s\S]+?)\$\$|(?<!\\)\$([^$\n]+)\$|\\\[([\s\S]*?)\\\]|\\\((.*?)\\\)/g)) {
      try {
        katex.renderToString(match[1] ?? match[2] ?? match[3] ?? match[4], { strict: "ignore", maxExpand: 300, maxSize: 25, trust: false });
      } catch {
        flags.push("Invalid or unsupported maths");
        break;
      }
    }
  }

  if (scan !== null && (f & (1 << 17)) !== 0) {
    if (!reference.text.trim()) {
      if (f & (1 << 13)) flags.push("Numbered title and sections have the same heading level");
      if (f & (1 << 12)) flags.push("Possible unfenced pseudocode");
    } else {
      layoutFontWarning(prose, reference, flags);
      if (f & (1 << 7)) flags.push("Figure caption without an image");
      if (f & (1 << 8)) flags.push("Fewer equation steps than the PDF");
      if (f & (1 << 9)) flags.push("Table column count differs from PDF");
      if (f & (1 << 10)) flags.push("Check merged table headers against PDF columns");
      if (f & (1 << 11)) flags.push("Check numeric table cells against PDF");
    }
  } else {
    layoutWarnings(prose, reference, flags);
  }

  if (scan !== null && (f & (1 << 15)) !== 0) {
    if (f & (1 << 14)) flags.push("Repeated line");
    if (scan[1] >= 15) {
      if (scan[2] > scan[1] * 0.2) flags.push(`${Math.round((100 * scan[2]) / scan[1])}% of longer PDF words unmatched`);
      if (scan[3] > 0 && w) {
        flags.push("Check identifiers · " + decoder.decode(new Uint8Array(w.memory.buffer, w.out_ptr(), w.out_len())));
      }
    }
  } else {
    compareWords(reference.text, md, flags, compiled);
  }

  if (!reference.code) {
    const hasNumeric = scan !== null && (f & (1 << 16)) !== 0 ? (f & (1 << 4)) !== 0 : numericTable(reference.text);
    const hasTable = scan !== null ? (f & (1 << 5)) !== 0 : /\||<table|\\begin\{(?:array|tabular|[bvp]?matrix)/i.test(prose);
    if (hasNumeric && !hasTable) flags.push("Possible missing table");
    const missingEq = scan !== null ? (f & (1 << 6)) !== 0 : (reference.text.match(/=/g)?.length ?? 0) >= 4 && !/[=$]/.test(prose);
    if (missingEq) flags.push("Possible missing equations");
  }

  const hasHeading = fenceHeadingOk ? (f & (1 << 2)) !== 0 : /^#+\s/m.test(prose);
  if (!hasHeading && reference.layout.size >= 6) {
    const first = reference.text.split("\n", 1)[0].trim().replace(/\s+/g, " ");
    const heights = [...reference.layout.values()].flatMap((row) => (row ? [row.height] : [])).sort((a, b) => a - b);
    if (/\p{L}{3}/u.test(first) && (reference.layout.get(first)?.height ?? 0) > 1.25 * heights[Math.floor(heights.length / 2)])
      flags.push("Possible missing heading");
  }
  if (hasHeading && reference.layout.size > 0) {
    const headings = [...prose.matchAll(/^(#{1,6})\s+(.+)$/gm)].flatMap((m) => {
      const h = reference.layout.get(m[2].trim());
      return h ? [{ height: h.height, level: m[1].length }] : [];
    });
    if (headings.some((h, i) => i > 0 && h.height < headings[0].height * 0.9 && h.level <= headings[0].level))
      flags.push("Heading levels differ from PDF sizes");
  }
  if (reference.code && !md.includes("```")) flags.push("Possible unfenced code");

  const needCodeLoop =
    !fenceHeadingOk || ((f & (1 << 18)) === 0 && ((f & (1 << 3)) !== 0 || reference.layout.size >= 4));
  if (needCodeLoop) {
    for (const block of md.matchAll(/^```[^\n]*\n([\s\S]*?)\n```/gm)) {
      if (/^\s*\d+\s*:=/m.test(block[1])) flags.push("Number used as an assignment target");
      const aligned = block[1].split("\n").flatMap((line) => {
        const row = reference.layout.get(line.trim().replace(/\s+/g, " "));
        return row ? [{ x: row.x, indent: line.length - line.trimStart().length }] : [];
      });
      if (aligned.length >= 4 && aligned.some((a, i) => aligned.slice(0, i).some((b) => Math.abs(b.x - a.x) < 1 && b.indent !== a.indent))) {
        flags.push("Code indentation differs from PDF");
        break;
      }
    }
  }
  return flags;
}

export async function outline(doc: PDFDocumentProxy) {
  const result: Chapter[] = [];
  const roots = (await doc.getOutline()) ?? [];
  for (const item of roots.length === 1 && roots[0].items.length ? roots[0].items : roots) {
    try {
      const dest = typeof item.dest === "string" ? await doc.getDestination(item.dest) : item.dest;
      if (!dest) continue;
      const index = typeof dest[0] === "number" ? dest[0] : await doc.getPageIndex(dest[0]);
      if (index >= 0 && index < doc.numPages) result.push({ page: index + 1, title: item.title });
    } catch {
      continue;
    }
  }
  return result;
}

export function chapters(bookmarks: Chapter[], pages: TextPage[], name: string) {
  const hints = bookmarks.length
    ? bookmarks
    : pages.flatMap(({ page, md }) => {
        const title = md.match(/^#\s+(.+)$/m)?.[1];
        return title ? [{ page, title }] : [];
      });
  const starts = new Map<number, string>();
  for (const h of hints) if (!starts.has(h.page)) starts.set(h.page, h.title);
  if (!starts.has(1)) starts.set(1, starts.size ? "Front matter" : name);
  return Array.from(starts, ([page, title]) => ({ page, title })).sort((a, b) => a.page - b.page);
}

export function joins(pages: TextPage[]) {
  return pages.flatMap(({ page, md }, i) => {
    const next = pages[i + 1];
    if (next?.page !== page + 1) return [];
    const left = [...md.trimEnd().matchAll(/^```([^\n]*)\n([\s\S]*?)\n```$/gm)].at(-1);
    const right = next.md.trimStart().match(/^```([^\n]*)\n([\s\S]*?)\n```/);
    if (!left || !right || !md.trimEnd().endsWith(left[0])) return [];
    if (left[1] && right[1] && left[1].trim() !== right[1].trim()) return [];
    const last = left[2].trimEnd().split("\n").at(-1) ?? "";
    const indent = Math.max(0, Math.min(32, last.match(/^ */)![0].length + (last.endsWith(":") ? 4 : 0) - right[2].match(/^ */)![0].length));
    return [
      { page, left: left[2].split("\n"), right: right[2].split("\n"), indent, enabled: false, columns: null as [number[], number[]] | null },
    ];
  });
}

export function align(pair: ReturnType<typeof joins>[number], left: Map<string, number>, right: Map<string, number>) {
  const fromPdf = (lines: string[], index: Map<string, number>) => lines.map((l) => (l.trim() ? (index.get(l.replace(/\s/g, "")) ?? -1) : 0));
  const a = fromPdf(pair.left, left),
    b = fromPdf(pair.right, right);
  if (!a.includes(-1) && !b.includes(-1) && [...a, ...b].some((n) => n > 0)) {
    pair.columns = [a, b];
    pair.indent = 0;
  }
}

export function joinedLines(pair: ReturnType<typeof joins>[number], side: 0 | 1) {
  return (side === 0 ? pair.left : pair.right).map((line, i) => {
    const extra = side === 1 ? Math.max(0, Math.min(32, pair.indent)) : 0;
    return pair.columns ? " ".repeat(pair.columns[side][i] + extra) + line.trimStart() : " ".repeat(extra) + line;
  });
}

export function embeddedProse(ref: Pick<Awaited<ReturnType<typeof source>>, "text" | "code" | "mono">, preview = false) {
  const text = ref.text.trim();
  if (/\b(?:fig(?:ure)?\.?\s*\d|diagram|chart|illustration|graph|table\s*\d)/i.test(text)) return null;
  if (ref.code || ref.mono || numericTable(text) || /[�=$∫∑√∂≤≥{}|]|\p{Co}/u.test(text)) return null;
  if ((text.match(/\p{L}{3,}/gu) ?? []).length < 12 || !/[.!?]/.test(text)) return null;
  const lines = text.split("\n").map((line) => line.trim());
  if (!preview && lines.filter((line) => line.length < 12).length > lines.length / 3) return null;
  return lines
    .join("\n")
    .replace(/(\p{L})-\n(\p{Ll})/gu, "$1$2")
    .replace(/([^.!?\n])\n(?=\p{Ll})/gu, "$1 ");
}

export function continuations(pages: TextPage[]) {
  return pages.flatMap(({ page, md }, i) => {
    const next = pages[i + 1];
    if (next?.page !== page + 1 || !/\p{L}-?$/u.test(md.trim()) || !/^\p{Ll}/u.test(next.md.trim())) return [];
    const left = md.trim().split("\n").at(-1)!;
    const right = next.md.trim().split("\n")[0];
    if (/^[#>|*-]|\]\(fig|\x60|\$/.test(left) || /\]\(fig|\x60|\$/.test(right)) return [];
    return [{ page, preview: left.slice(-65) + " ↵ " + right.slice(0, 65), enabled: false }];
  });
}
