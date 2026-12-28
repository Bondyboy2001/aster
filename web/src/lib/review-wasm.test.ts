import { expect, test } from "vitest";
import { compareWords, issues, numericTable, reviewReady } from "./review";
import { safeHtml } from "./markdown";

const baseRef = { text: "", layout: new Map(), indents: new Map(), mono: 0, code: false };
const page = (md: string, truncated = false) => ({ page: 1, md, truncated });

test("review scanner counts numeric columns on distinct lines", async () => {
  expect(await reviewReady).toBe(true);
  for (const prefix of ["text ".repeat(60), "π ".repeat(200), "x".repeat(70000)]) {
    for (const row of ["1  2  -3", " +1\t\t2   3.0 ", "1  −2  3"]) {
      expect(numericTable(prefix + "\n" + (row + "\n").repeat(3))).toBe(true);
      expect(numericTable(prefix + "\n" + (row + "\n").repeat(2))).toBe(false);
    }
    expect(numericTable(prefix + "\n" + "1 2 3\n".repeat(20))).toBe(false);
  }
});

test("review compares words, missing identifiers and repeated lines like the original scanner", async () => {
  expect(await reviewReady).toBe(true);
  const reference = "Word token_id missing_A name_b test_12 token_id alpha be-\nta ".repeat(40);
  const line = "Someone wrote a long line. ".repeat(5);
  for (const md of [line + "\n " + line, line.toUpperCase() + "\n" + line, "word TOKEN_ID beta", reference, "π", "x".repeat(70000)]) {
    const actual: string[] = [], expected: string[] = [];
    compareWords(reference, md, expected, false);
    compareWords(reference, md, actual);
    expect(actual).toEqual(expected);
  }
  const flags: string[] = [];
  compareWords(reference, line + "\n" + line, flags);
  expect(flags).toContain("Repeated line");
  expect(flags).toContain("Check identifiers · token_id, missing_a, name_b, test_12");
});

test("review issues matches JS across layout, tables, equations, code, Unicode and oversized pages", async () => {
  expect(await reviewReady).toBe(true);
  const layout = new Map([
    ["Chemistry", { x: 20, height: 18 }],
    ["Methods", { x: 20, height: 14 }],
    ["Results", { x: 20, height: 14 }],
    ...["This is the first long line of prose", "This is the second long line of prose", "This is the third long line of prose"].map(
      (s) => [s, { x: 20, height: 11 }] as const,
    ),
  ]);
  const longLine = "Repeated sentence for detection across the document page output. ".repeat(2);
  const richMd =
    "# Section 1.2 Methods\n\n" +
    "The stochastic gradient estimator computes updates across mini_batch samples.\n".repeat(4) +
    "\n$$\n\\sum_{i=1}^n x_i = y_i\n$$\n\n| Year | Count | Rate |\n| --- | --- | --- |\n| 2018 | 123 | 0.45 |\n| 2019 | 124 | 0.46 |\n| 2020 | 125 | 0.47 |\n";
  const richRef =
    "Fig. 2. Overview\n∫ x = y\n= z\n" +
    "The stochastic gradient estimator computes updates across token_id samples.\n".repeat(4) +
    "Year   Count   Rate\n2018   123   0.45\n2019   124   0.49\n2020   125   0.47\n";

  const cases: [string, typeof baseRef, boolean?][] = [
    ["", baseRef],
    ["```\n$\n```" + " ".repeat(80), baseRef],
    ["$\\madeupcommand$" + " text".repeat(20), baseRef],
    ["```\n1 := 0\n```\n```\n2 := 1\n```" + " ".repeat(40), baseRef],
    [longLine + "\n" + longLine, baseRef],
    ["# Problem 7. Example\n# Setup\n" + "prose line here ".repeat(6), baseRef],
    ["# Problem 7. Example\n## Setup\n```\nx := 1\nreturn x\n```" + " ".repeat(30), baseRef],
    ["while ready do if x then stop\n" + "padding text ".repeat(8), baseRef],
    ["while\u00a0ready\u00a0do\u00a0if\u00a0x\u00a0then\u00a0stop\n" + "padding text ".repeat(8), baseRef],
    ["# \u00a0Café 1. Intro\n# \u00a0Other\n" + "padding ".repeat(10), baseRef],
    ["## Chemistry\nMethods\nResults\n" + "body ".repeat(20), { ...baseRef, text: "Chemistry\nMethods\nResults", layout }],
    [richMd, { ...baseRef, text: richRef }],
    [richMd, { ...baseRef, text: richRef, code: true }],
    ["<table><tr><th colspan=\"2\">Year Count</th></tr><tr><td>2017</td><td>−18</td></tr></table>" + " ".repeat(20), { ...baseRef, text: "Year   Count\n2017   -18\n2018   22\n2020   26" }],
    ["|2017 18|\n|2018 22|\n|2020 26|\n" + " ".repeat(40), { ...baseRef, text: "Year   Count\n2017   18\n2018   22\n2020   26" }],
    ["$\\sum x=y, x\\ne 1$" + " ".repeat(40), { ...baseRef, text: "∑ x = y\nx \u0338 = 1" }],
    ["No tables or equations here at all. ".repeat(4), { ...baseRef, text: "a = 1\nb = 2\nc = 3\nd = 4\n1  2  3\n4  5  6\n7  8  9" }],
    ["word TOKEN_ID beta", { ...baseRef, text: "Word token_id missing_A name_b test_12 token_id alpha be-\nta ".repeat(40) }],
    ["x".repeat(70000), { ...baseRef, text: "a  b  c\n1  2  3\n4  5  6\n7  8  9" }],
    ["unclosed\n" + "```\ncode\n" + "text ".repeat(20), baseRef],
    ["plain", { ...baseRef, text: "a = 1\n".repeat(5) }, true],
  ];

  for (const [md, rf, truncated] of cases) {
    expect(issues(page(md, truncated), rf, true)).toEqual(issues(page(md, truncated), rf, false));
  }
});

test("safeHtml WASM matches JS sanitizer across tags, spans, escapes and edge cases", async () => {
  expect(await reviewReady).toBe(true);
  const bigTable =
    `<table class="table table-bordered" border="1">\n<thead><tr><th colspan="2" style="color:red">Header</th><th rowspan="2" onclick="x()">Col</th></tr></thead>\n<tbody>\n` +
    `<tr><td class="num" data-id="1">123.45</td><td align="right"><b>value</b> & <em>test</em></td><td class="x">99%</td></tr>\n`.repeat(200) +
    `</tbody></table>\n<script>alert(1)</script>`;
  const cases = [
    "",
    "plain text without any special characters at all for fast path check 1234567890",
    "a < b & c > d ".repeat(10),
    '<table class="x"><tr><td colspan="2" onclick="evil()">a</td></tr></table>'.repeat(3),
    '<script>alert(1)</script><img src=x onerror="y">' + "padding ".repeat(10),
    '<TH COLSPAN=3 ROWSPAN=\'1234\' data-x="colspan=9" colspan="12"rowspan="2" xcolspan="5">hi</TH>',
    '<td colspan="2\'>mismatch quote ok</td><a_b>not a tag</a_b>' + "padding ".repeat(10),
    '<table\nclass="m">\n<td\nrowspan\n=\n"4">π 😀 & <unknown attr="1"></td></table>' + " ".repeat(20),
    '<td colspan=\u00a0"2">nbsp whitespace inside attrs</td>' + " ".repeat(20),
    '<td colspan="1234">four digits</td><unclosed attr="x' + " ".repeat(30),
    bigTable,
    bigTable.repeat(4),
  ];
  for (const html of cases) {
    expect(safeHtml(html, true)).toBe(safeHtml(html, false));
  }
});
