import { describe, expect, it } from "vitest";
import { joinPages, renderPage, safeHtml, streamingSplit, streamingText, withFigures } from "./markdown";

describe("streaming", () => {
  it("takes each block's label and box off, and leaves page numbers and figure descriptions out", () => {
    const raw = [
      "![page_number](910,33,925,46) 3",
      "",
      "![title](80,60,500,80) Results",
      "",
      "![image](86,77,493,162) Quantum circuit diagram",
      "with four qubits.",
      "",
      "![formula](80,90,500,120) $$x^2$$",
      "![text+](80,130,500,160) and so on",
      "![table](1,2,3,4)",
    ].join("\n");
    expect(streamingText(raw)).toBe(["Results", "", "$$x^2$$", "and so on", ""].join("\n"));
  });

  it("leaves text that isn't a block's first line alone", () => {
    expect(streamingText("plain ![x](1,2,3,4) inside\n![Alt](fig1.png)")).toBe("plain ![x](1,2,3,4) inside\n![Alt](fig1.png)");
  });

  it("splits settled paragraphs without cutting inside fences, display maths, or tables", () => {
    const md = "First para.\n\nSecond para.\n\nTail";
    const at = streamingSplit(md);
    expect(md.slice(0, at)).toBe("First para.\n\nSecond para.\n\n");
    expect(md.slice(at)).toBe("Tail");

    expect(streamingSplit("Intro\n\n```\ncode\n\nmore")).toBe("Intro\n\n".length);
    expect(streamingSplit("Intro\n\n$$\na = 1\n\nb = 2")).toBe("Intro\n\n".length);
    expect(streamingSplit("Intro\n\n<table>\n\n<tr><td>x</td></tr>")).toBe("Intro\n\n".length);
    expect(streamingSplit("Single para without blank line")).toBe(0);
    expect(streamingSplit("")).toBe(0);
    expect(streamingSplit("First\n\n")).toBe("First\n\n".length);
  });

  it("returns empty string on empty input and matches incremental suffix splits", () => {
    expect(streamingText("")).toBe("");
    const full = "Para one.\n\nPara two.\n\nPara three.\n\nTail";
    const first = streamingSplit("Para one.\n\nPara two");
    expect(full.slice(0, first)).toBe("Para one.\n\n");
    const next = first + streamingSplit(full.slice(first));
    expect(next).toBe(streamingSplit(full));
  });
});

describe("boxes", () => {
  const md = "# Title\n\nSome text\nover two lines.\n\n$$\nx^2\n$$\n\n| a | b |\n| - | - |\n| 1 | 2 |";
  const boxes = [
    { line: 0, end: 1, box: [10, 20, 30, 40] },
    { line: 2, end: 4, box: [1, 2, 3, 4] },
    { line: 5, end: 8, box: [5, 6, 7, 8] },
    { line: 9, end: 12, box: [9, 9, 99, 99] },
  ] as const;

  it("mark each block with where it is on the page", () => {
    const html = renderPage(md, null, boxes.map((b) => ({ ...b, box: [...b.box] as [number, number, number, number] })));
    expect(html).toContain('<h1 data-line="0" data-box="10,20,30,40">');
    expect(html).toContain('<p data-line="2" data-box="1,2,3,4">');
    expect(html).toContain('<div class="math-display" data-line="5" data-box="5,6,7,8">');
    expect(html).toContain('<table data-line="9" data-box="9,9,99,99">');
  });

  it("are left off without any; each block still says its first line", () => {
    const html = renderPage(md, null);
    expect(html).not.toContain("data-box");
    expect(html).toContain('<p data-line="2">');
    expect(html).toContain('<div class="math-display" data-line="5">');
  });
});

describe("whole document", () => {
  it("joins pages in order, each marked as in a saved note, figures resolved", () => {
    const pages = [
      [3, { md: "Last ![](fig1.png)", figBase: "/f/3/" }],
      [1, { md: "# First\n", figBase: null }],
    ] as const;
    expect(joinPages(pages, (b) => `http://x${b}`)).toBe("# First\n\nLast ![](http://x/f/3/fig1.png)\n");
    expect(joinPages([], (b) => b)).toBe("");
  });
});

describe("figures", () => {
  it("point at the page's folder once it has one", () => {
    expect(withFigures("a ![image](fig1.png) b ![](fig12.png)", "/api/figures/k/s/")).toBe("a ![image](/api/figures/k/s/fig1.png) b ![](/api/figures/k/s/fig12.png)");
    expect(withFigures("![x](fig1.png)", "/api/figures/k/s")).toBe("![x](/api/figures/k/s/fig1.png)");
    expect(withFigures("![x](fig1.png)", null)).toBe("![x](fig1.png)");
  });

  it("allow escaped brackets in the alt, and leave other images alone", () => {
    expect(withFigures(String.raw`![a \] b](fig2.png)`, "/f/")).toBe(String.raw`![a \] b](/f/fig2.png)`);
    expect(withFigures("![x](other.png) ![x](fig1.jpg)", "/f/")).toBe("![x](other.png) ![x](fig1.jpg)");
    expect(withFigures("![a](fig1.png)\n![b](fig2.png)", "/f/")).toBe("![a](/f/fig1.png)\n![b](/f/fig2.png)");
  });

  it("render as images", () => {
    expect(renderPage("![chart](fig1.png)", "/api/figures/k/s/")).toContain('<img src="/api/figures/k/s/fig1.png" alt="chart">');
  });
});

describe("maths", () => {
  it("renders inline and display formulas with KaTeX", () => {
    const html = renderPage("Let $x^2$ be.\n\n$$\n\\int_0^1 f\n$$\n", null);
    expect(html).toContain('class="katex"');
    expect(html).toContain('<div class="math-display" data-line="2">');
    expect(html).toContain("katex-display");
  });

  it("leaves escaped dollars and prices as text", () => {
    const html = renderPage(String.raw`costs \$5 and $ 6`, null);
    expect(html).not.toContain("katex");
    expect(html).toContain("$5");
  });

  it("keeps an unclosed display formula as text while it streams", () => {
    const html = renderPage("$$\n\\frac{a}{", null);
    expect(html).not.toContain("katex-display");
  });

  it("shows bad TeX as its source", () => {
    const text = renderPage(String.raw`$\frac{$`, null).replace(/<[^>]*>/g, "");
    expect(text).toContain(String.raw`\frac{`);
  });

  it("renders a one-line display formula", () => {
    expect(renderPage("$$ a = b $$", null)).toContain("katex-display");
  });
});

describe("raw HTML", () => {
  it("lets plain table markup through with spans only", () => {
    expect(safeHtml('<table class="x"><tr><td colspan="2" onclick="evil()">a</td></tr></table>')).toBe('<table><tr><td colspan="2">a</td></tr></table>');
  });

  it("shows anything else as text", () => {
    expect(safeHtml('<script>alert(1)</script><img src=x onerror="y">')).toBe('&lt;script&gt;alert(1)&lt;/script&gt;&lt;img src=x onerror="y"&gt;');
    expect(renderPage('<iframe src="x"></iframe>', null)).not.toContain("<iframe");
  });

  it("renders GFM tables", () => {
    expect(renderPage("| a | b |\n|---|---|\n| $x$ | 2 |", null)).toMatch(/<table data-line="0">[\s\S]*katex/);
  });
});
