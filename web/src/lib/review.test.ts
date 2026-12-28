import { describe, expect, it, vi } from "vitest";
import { better, continuations, embeddedProse, chapters, issues, joins, search, source } from "./review";
import { estimate, learnRate } from "./cost";

const page = (page: number, md: string) => ({ page, md, truncated: false });
const ref = { text: "", layout: new Map(), indents: new Map(), mono: 0, code: false };
describe("reader tools", () => {
  it("finds Unicode text in unloaded page data", () => {
    expect(search([page(101, "Other"), page(500, "A naïve approach")], "NAÏVE")[0]).toMatchObject({ page: 500, match: "naïve" });
  });
  it("checks maths outside code, identifiers and repeated lines", () => {
    expect(issues(page(1, "```\n$\n```"), ref)).toEqual([]);
    expect(issues(page(1, "$\\madeupcommand$"), ref)).toContain("Invalid or unsupported maths");
    expect(issues(page(1, "```\n1 := 0\n```"), ref)).toContain("Number used as an assignment target");
    expect(issues(page(1, ("repeat ".repeat(20) + "\n").repeat(2)), ref)).toContain("Repeated line");
  });
  it("respects heading hierarchy and whitespace when comparing to a PDF", () => {
    const layout = new Map([
      ["Title", { x: 20, height: 20 }],
      ["Detail", { x: 20, height: 14 }],
    ]);
    expect(issues(page(1, "# Title\n# Detail"), { ...ref, layout })).toHaveLength(1);
    expect(issues(page(1, "# Title\n## Detail"), { ...ref, layout })).toHaveLength(0);
  });
  it("does not join different languages or nonadjacent pages", () => {
    const first = page(2, "```python\ndef f():\n```");
    expect(joins([first, page(3, "```python\nreturn 3\n```")])[0]).toMatchObject({ indent: 4, enabled: false });
    expect(joins([first, page(3, "```js\nfoo()\n```")])).toEqual([]);
    expect(joins([first, page(4, "```\nfoo()\n```")])).toEqual([]);
  });
  it("keeps front matter and deduplicates page targets", () => {
    expect(
      chapters(
        [
          { page: 4, title: "A" },
          { page: 4, title: "B" },
        ],
        [],
        "Book",
      ),
    ).toEqual([
      { page: 1, title: "Front matter" },
      { page: 4, title: "A" },
    ]);
  });
  it("detects code despite PDF word spacing", async () => {
    const pdf = {
      getPage: async () => ({
        getTextContent: async () => ({ styles: {}, items: [{ str: "def   square(x):", transform: [1, 0, 0, 1, 1], height: 14 }] }),
      }),
    };
    expect((await source(pdf as unknown as Parameters<typeof source>[0], 1)).code).toBe(true);
  });
  it("learns elapsed time separately per model and batch size", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: store.get.bind(store), setItem: store.set.bind(store) });
    try {
      learnRate("surya", 100, 99);
      expect(estimate("surya", 100, null)).toMatchObject({ learned: true, duration: 100 });
      expect(estimate("surya", 500, null).learned).toBe(false);
      expect(estimate("chandra", 100, null).learned).toBe(false);
      learnRate("surya", 100, 198);
      expect(estimate("surya", 100, null).duration).toBeCloseTo(135);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

it("limits local extraction to plausible prose", () => {
  const text = "A simple example with many common words should convert easily without any additional requests.";
  expect(embeddedProse({ ...ref, text })).toBe(text);
  const headed = { ...ref, text: "Section 1\n" + text };
  expect(embeddedProse(headed)).toBeNull();
  expect(embeddedProse(headed, true)).toContain(text);
  expect(embeddedProse({ ...ref, text: text + " Figure 1" })).toBeNull();
  expect(embeddedProse({ ...ref, text: text + " = 1" })).toBeNull();
  expect(embeddedProse({ ...ref, text, mono: 10 })).toBeNull();
});
it("requires adjacent prose and explicit approval", () => {
  expect(continuations([page(1, "Part of"), page(2, "a sentence.")])[0].enabled).toBe(false);
  expect(continuations([page(1, "Part of"), page(3, "a sentence.")])).toEqual([]);
  expect(continuations([page(1, "# Heading"), page(2, "body")])).toEqual([]);
});
it("rejects incomplete or equally flagged retries", () => {
  expect(better(page(1, "ok"), [], ["issue"])).toBe(true);
  expect(better(page(1, " "), [], ["issue"])).toBe(false);
  expect(better({ ...page(1, "ok"), truncated: true }, [], ["issue"])).toBe(false);
  expect(better(page(1, "ok"), ["issue"], ["issue"])).toBe(false);
});

describe("layout and transcription warnings", () => {
  const check = (text: string, md: string) => issues(page(1, md), { ...ref, text });
  it("distinguishes missing subheads from a consistent depth offset", () => {
    const text = "Chemistry\nMethods\nResults";
    const layout = new Map([
      ["Chemistry", { x: 20, height: 18 }],
      ["Methods", { x: 20, height: 14 }],
      ["Results", { x: 20, height: 14 }],
      ...["This is the first long line of prose", "This is the second long line of prose", "This is the third long line of prose"].map(
        (s) => [s, { x: 20, height: 11 }] as const,
      ),
    ]);
    const scan = (md: string) => issues(page(1, md), { ...ref, text, layout });
    expect(scan("## Chemistry\n### Methods\n### Results")).toEqual([]);
    expect(scan("## Chemistry\nMethods\nResults")).toContain("Check title and subheadings against PDF font sizes");
  });
  it("detects flat numbered sections and bare pseudocode without PDF text", () => {
    expect(check("", "# Problem 7. Example\n# Setup")).toHaveLength(1);
    expect(check("", "while ready do if x then stop")).toHaveLength(1);
    expect(check("", "# Problem 7. Example\n## Setup\n```\nx := 1\nreturn x\n```")).toEqual([]);
    expect(check("", "# North\n# South")).toEqual([]);
  });
  it("checks for captioned images and missing equation steps", () => {
    const caption = "Fig. 3. Overview";
    expect(check(caption, "A summary")).toHaveLength(1);
    expect(check(caption, "![chart](fig1.png)")).toEqual([]);
    expect(check("∫ x = y\n= z", "$\\int x=y$")).toHaveLength(1);
    expect(check("∫ x = y\n= z", "$\\int x=y=z$")).toEqual([]);
    expect(check("∑ x = y\nx \u0338 = 1", "$\\sum x=y, x\\ne 1$")).toEqual([]);
  });
  it("flags altered cells, collapsed columns and merged headers", () => {
    const text = "Year   Count\n2017   18\n2018   22\n2020   26";
    const md = "|Year|Count|\n|---|---|\n|2017|18|\n|2018|22|\n|2020|26|";
    expect(check(text, md)).toEqual([]);
    expect(check(text, md.replace("22", "23"))).toContain("Check numeric table cells against PDF");
    expect(check(text, "|2017 18|\n|2018 22|\n|2020 26|")).toContain("Table column count differs from PDF");
    expect(check(text, '<table><tr><th colspan="2">Year Count</th></tr></table>')).toContain("Check merged table headers against PDF columns");
  });
});
