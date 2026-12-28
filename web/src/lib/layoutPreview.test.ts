// @vitest-environment jsdom
import { expect, it } from "vitest";
import { renderPage, streamingText } from "./markdown";

it("previews Chandra at every chunk boundary, including inside tags", () => {
  const raw = '<div data-bbox="178 71 212 90" data-label="Page-Header">18</div>' +
    '<div data-label="Section-Header" data-bbox="178 120 528 147"><h2>2.1 Linear algebra</h2></div>' +
    '<div data-label="Image"><img alt="bottle"/></div>' +
    '<div data-label="Text"><p>A <b>tensor</b> <math>X</math> is an array.</p></div>' +
    '<div data-label="Equation-Block"><math display="block">X = 2</math></div>';
  for (let i = 1; i <= raw.length; i++) {
    expect(streamingText(raw.slice(0, i))).not.toMatch(/[<>]|data-|18|bottle/);
  }
  expect(streamingText(raw.split("array")[0])).toContain("A **tensor** $X$ is an");
  const md = streamingText(raw);
  expect(md).toBe("## 2.1 Linear algebra\n\nA **tensor** $X$ is an array.\n\n$$X = 2$$");
  const html = renderPage(md, null);
  expect(html).toContain("<h2 ");
  expect(html).toContain("<strong>tensor</strong>");
  expect(html).toContain('class="math-display"');
});

it("hides compact Surya labels and incomplete coordinates", () => {
  const raw = "<|Text|><|1|><|2|><|3|><|4|>One &amp; two<|Image|><|1|><|2|><|3|><|4|>hidden";
  for (let i = 1; i <= raw.length; i++) {
    expect(streamingText(raw.slice(0, i))).not.toMatch(/[<>|]|hidden/);
  }
  expect(streamingText(raw)).toBe("One & two");
});

it("renders streamed table cells without passing model attributes through", () => {
  const md = streamingText('<div data-label="Table"><table onclick="bad()"><tr><th>Size</th></tr><tr><td>42');
  expect(md).toBe("| Size |\n| --- |\n| 42 |");
  expect(renderPage(md, null)).toContain("<table ");
});
