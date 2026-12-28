// The UI against a stubbed API (no backend).
// SCREENSHOT=<path> also saves the main view at 1440×900 (SCREENSHOT_PHONE
// the 640×820 narrow one).
import { expect, test, type Page } from "@playwright/test";
import { MATHS_MD, blankPdf, defaultStub, savedAs, stubApi } from "./stub";

/** pdf.js has drawn the page showing. */
async function drawn(page: Page) {
  await expect(page.locator(".pdfViewer .page canvas").first()).toBeVisible();
  await page.waitForTimeout(600);
}

test("proofreader: sidebar, toolbar and split panes", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");

  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  const panel = (await sidebar.boundingBox())!;
  expect(panel.x).toBe(0);
  expect(panel.height).toBe(900);
  await expect(sidebar.getByRole("link", { name: "Reader" })).toHaveAttribute("aria-current", "page");
  await expect(sidebar.getByRole("link", { name: "Benchmark" })).toBeVisible();
  await expect(sidebar.getByText("Library")).toHaveCount(0);
  await expect(sidebar.locator('.doc[aria-current="true"]')).toContainText("Stochastic calculus notes");
  const reader = page.getByRole("main", { name: "Page" });
  await expect(reader.getByRole("button", { name: "Model" })).toHaveText("LightOnOCR");
  await expect(reader.getByRole("button", { name: "Pages", exact: true })).toHaveText("All 3 pages");

  // Run (and Stop, as a job runs) right under the choices; Save is a page tool.
  await expect(reader.getByRole("toolbar", { name: "Convert" }).getByRole("button", { name: "Run", exact: true })).toBeEnabled();
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeEnabled();
  await expect(page.getByRole("button", { name: "Save to notes" })).toBeEnabled();
  await expect(page.getByRole("progressbar", { name: "Converting" })).toBeAttached();

  await expect(reader.getByRole("button", { name: "Export" })).toBeVisible();
  await expect(reader.getByRole("button", { name: "Edit", exact: true })).toBeEnabled();
  await expect(reader.getByRole("region", { name: "This page" }).getByRole("button").last()).toHaveText("Save to notes");

  // The PDF page and its markdown side by side.
  await expect(page.locator(".markdown .katex").first()).toBeVisible();
  await expect(page.getByTitle("Page time")).toHaveText("6.4 s");
  await drawn(page);
  const pdfBox = (await page.locator(".sheet.pdf").boundingBox())!;
  const mdBox = (await page.locator(".sheet.md").boundingBox())!;
  expect(pdfBox.x).toBeGreaterThan(panel.width);
  expect(mdBox.x).toBeGreaterThan(pdfBox.x + pdfBox.width);
  expect(mdBox.x + mdBox.width).toBeCloseTo(1440, 0);
  expect(mdBox.width).toBeCloseTo((1440 - panel.width) / 2, 0);
  const count = page.getByTitle("Go to page", { exact: true });
  await expect(count).toHaveText("Page 1 of 3");
  expect((await count.boundingBox())!.y).toBeLessThan(mdBox.y);

  // Always light, whatever the system says.
  await page.emulateMedia({ colorScheme: "dark" });
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(244, 243, 240)");
  await page.emulateMedia({ colorScheme: "light" });

  if (process.env.SCREENSHOT) {
    await drawn(page);
    await page.screenshot({ path: process.env.SCREENSHOT });
  }
});

test("proofreader toolbar zooms, edits and opens export", async ({ page }) => {
  const stub = defaultStub();
  stub.docs[0].running = false;
  stub.events.a1 = [];
  await stubApi(page, stub);
  await page.goto("/");
  await drawn(page);
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  await button("Zoom in").click();
  await expect(page.locator(".side").first()).toContainText("125%");
  await button("Zoom out").click();
  await expect(page.locator(".side").first()).toContainText("100%");
  await button("Edit").click();
  await expect(page.getByRole("textbox", { name: "Markdown of page 1" })).toBeFocused();
  await button("Cancel editing").click();
  await button("Export").click();
  await expect(page.getByRole("heading", { name: "Export Markdown" })).toBeVisible();
});

test("turning the page turns the sheet and tells the job", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.goto("/");

  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 2 of 3");
  // The streaming page, with its caret.
  await expect(page.locator(".markdown")).toContainText("3. Results");
  await expect(page.locator(".markdown.streaming")).toBeVisible();
  await expect.poll(() => stub.focuses).toContainEqual({ page: 2 });

  // The arrows under the sheet, and the keyboard.
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 3 of 3");
  await expect(page.getByRole("button", { name: "Next page" })).toBeDisabled();
  await page.locator("body").press("ArrowLeft");
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 2 of 3");
  await page.getByRole("button", { name: "Previous page" }).click();
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 1 of 3");
  await expect(page.getByTitle("Page time")).toHaveText("6.4 s");
});

test("the trackpad never turns the page; the arrow keys do", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");
  const count = page.getByTitle("Go to page", { exact: true });
  await expect(count).toHaveText("Page 1 of 3");
  await expect(page.locator(".markdown .katex").first()).toBeVisible();

  // Swipes and scrolls over either sheet stay on the page.
  for (const sheet of [".sheet.md", ".sheet.pdf"]) {
    const box = (await page.locator(sheet).boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    for (let i = 0; i < 8; i++) await page.mouse.wheel(40, 0);
    await page.mouse.wheel(0, 300);
  }
  await expect(count).toHaveText("Page 1 of 3");

  // One page on from page 1, so the wheel turned none.
  await page.locator("body").press("ArrowRight");
  await expect(count).toHaveText("Page 2 of 3");
});

test("Copy all puts every converted page's markdown on the clipboard", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.addInitScript(() => {
    (window as unknown as { copied: string[] }).copied = [];
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: async (t: string) => void (window as unknown as { copied: string[] }).copied.push(t) },
    });
  });
  await page.goto("/");
  await expect(page.getByTitle("Page time")).toBeVisible();

  await page.getByRole("button", { name: "Copy all markdown" }).click();
  await expect(page.getByText("Copied 1 of 3 pages.")).toBeVisible();
  const [text] = await page.evaluate(() => (window as unknown as { copied: string[] }).copied);
  // Page 1 only, as in a saved note: no page marks.
  expect(text).toBe(`${MATHS_MD.trim()}\n`);
});

test("sidebar documents: pick, move with the arrows, delete", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  page.on("dialog", () => {
    throw new Error("native dialog shown");
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");
  const docs = page.getByRole("region", { name: "Documents" });
  await expect(docs).toBeVisible();
  // In the left sidebar.
  const box = (await docs.boundingBox())!;
  expect(box.x + box.width).toBeLessThan(230);
  await expect(docs.getByRole("button", { name: "Add PDF" })).toBeVisible();
  await expect(docs.locator(".doc", { hasText: "Rough paths" })).toContainText("12/120");
  await expect(docs.locator(".doc", { hasText: "Measure theory" })).toContainText("41/41");
  await expect(docs.getByRole("img", { name: "Converting" })).toBeVisible();
  await expect(docs.getByRole("img", { name: "Done", exact: true })).toBeVisible();
  await expect(docs.getByRole("img", { name: "Part done" })).toBeVisible();

  // Picking one opens it; the list stays.
  await docs.locator(".doc", { hasText: "Measure theory" }).click();
  await expect(docs.locator(".doc", { hasText: "Measure theory" })).toHaveAttribute("aria-current", "true");

  // The arrow keys move between the rows.
  await docs.locator(".doc", { hasText: "Measure theory" }).focus();
  await page.keyboard.press("ArrowDown");
  await expect(docs.locator(".doc", { hasText: "Rough paths" })).toBeFocused();

  // Delete on hover asks in the app, not with window.confirm.
  await docs.locator("li", { hasText: "Rough paths" }).hover();
  await docs.getByRole("button", { name: "Delete Rough paths.pdf" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  await expect(docs.locator(".doc", { hasText: "Rough paths" })).toHaveCount(0);
  await expect(docs.locator(".doc")).toHaveCount(2);
});

test("Pages menu: a text button with a tick; Range keeps a field beside it", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.goto("/");
  const scope = page.getByRole("button", { name: "Pages", exact: true });
  await expect(scope).toHaveText("All 3 pages");
  await scope.click();
  const menu = page.getByRole("menu", { name: "Pages", exact: true });
  await expect(menu.getByRole("menuitemradio", { name: "All" })).toHaveAttribute("aria-checked", "true");
  await menu.getByRole("menuitemradio", { name: "Range" }).click();
  await expect(menu.getByRole("menuitemradio", { name: "Range" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("textbox", { name: "Range" })).toHaveValue("1–3");
  await page.getByRole("textbox", { name: "Range" }).fill("2-3");
  await page.getByRole("textbox", { name: "Range" }).press("Enter");
  await expect.poll(() => stub.runs).toEqual([{ pages: [2, 3] }]);
  await expect(menu).toHaveCount(0);
  await expect(scope).toHaveText("Pages 2–3");
  await scope.click();
  await page.getByRole("menuitemradio", { name: "All" }).click();
  await expect(scope).toHaveText("All 3 pages");
  await expect(menu).toHaveCount(0);
  await page.getByRole("button", { name: "Run", exact: true }).click();
  await expect.poll(() => stub.runs).toEqual([{ pages: [2, 3] }, { pages: [1, 2, 3] }]);
});

test("Save: incomplete asks in the app, Save done pages saves, a toast says so", async ({ page }) => {
  const stub = defaultStub();
  stub.saveAnswer = (b) => (b.onlyDone ? { status: 200, body: savedAs("/Users/hb/notes/Stochastic calculus notes.md") } : { status: 409, body: { kind: "incomplete", message: "Pages missing" } });
  await stubApi(page, stub);
  await page.goto("/");
  await page.getByRole("button", { name: "Save to notes" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText("Not every page is converted");
  await dialog.getByRole("button", { name: "Save done pages" }).click();
  const toast = page.getByRole("status").getByRole("link", { name: /Saved\./ });
  await expect(toast).toBeVisible();
  await expect(toast).toHaveAttribute("title", "/Users/hb/notes/Stochastic calculus notes.md");
  expect(stub.saves).toEqual([{ onlyDone: false }, { onlyDone: true }]);
  // Gone after 3 s.
  await expect(toast).toHaveCount(0, { timeout: 5000 });
});

test("not connected: the Connect form stands in for the markdown", async ({ page }) => {
  const stub = defaultStub();
  stub.status = { state: "notConnected" };
  stub.docs[0].running = false;
  stub.docs[0].done = 0;
  stub.pages.a1 = [];
  stub.events.a1 = [];
  await stubApi(page, stub);
  await page.goto("/");
  await expect(page.locator(".sheet.md").getByRole("form", { name: "Connect" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Connect" })).toBeDisabled();
});

test("unreachable: an icon with the reason as its tooltip", async ({ page }) => {
  const stub = defaultStub();
  stub.status = { state: "unreachable", message: "Modal is down", refused: false };
  await stubApi(page, stub);
  await page.goto("/");
  await expect(page.getByRole("img", { name: "Server unreachable: Modal is down" })).toHaveAttribute("data-tip", "Modal is down");
});

test("a narrow window: page actions under the sheet, and the page scrolls", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.setViewportSize({ width: 640, height: 820 });
  await page.goto("/");
  await expect(page.locator(".markdown .katex").first()).toBeVisible();
  // pdf.js scrolls its page into view as the PDF loads (here, the whole
  // page scrolls): wait for it, so it doesn't undo the scroll to Save below.
  await expect(page.locator(".pdfViewer .page canvas").first()).toBeVisible();

  // The markdown under the PDF, page actions under both.
  const pdfSheet = (await page.locator(".sheet.pdf").boundingBox())!;
  const sheet = (await page.locator(".sheet.md").boundingBox())!;
  expect(sheet.y).toBeGreaterThan(pdfSheet.y + pdfSheet.height);
  const inspector = (await page.getByRole("region", { name: "This page" }).boundingBox())!;
  expect(inspector.y).toBeGreaterThanOrEqual(sheet.y + sheet.height - 1);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(640);
  if (process.env.SCREENSHOT_PHONE) {
    await drawn(page);
    await page.screenshot({ path: process.env.SCREENSHOT_PHONE });
  }

  // Save and the documents are a scroll away.
  const save = page.getByRole("button", { name: "Save to notes" });
  await save.scrollIntoViewIfNeeded();
  await expect(save).toBeInViewport();
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 2 of 3");
  await expect(page.locator(".markdown")).toContainText("3. Results");
});

test("empty: only Add PDF", async ({ page }) => {
  const stub = defaultStub();
  stub.docs = [];
  await stubApi(page, stub);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Add PDF" })).toHaveCount(1);
  await expect(page.getByRole("region", { name: "This page" })).toHaveCount(0);
});

test("the document and page open last open again", async ({ page }) => {
  const stub = defaultStub();
  stub.files.c3 = blankPdf(120);
  await stubApi(page, stub);
  await page.goto("/");
  await page.getByRole("region", { name: "Documents" }).locator(".doc", { hasText: "Rough paths" }).click();
  await page.getByTitle("Go to page", { exact: true }).click();
  await page.getByRole("textbox", { name: "Go to page" }).fill("3");
  await page.getByRole("textbox", { name: "Go to page" }).press("Enter");
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 3 of 120");
  await page.reload();
  await expect(page.locator('.doc[aria-current="true"]')).toContainText("Rough paths");
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 3 of 120");
});

test("Run includes the visible page in the first batch of a book", async ({ page }) => {
  const stub = defaultStub();
  stub.files.c3 = blankPdf(120);
  await stubApi(page, stub);
  await page.addInitScript(() => localStorage.setItem("aster:place", JSON.stringify({ doc: "c3", pages: { c3: 84 } })));
  await page.goto("/");
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 84 of 120");
  await page.getByRole("button", { name: "Run", exact: true }).click();
  await expect.poll(() => stub.runs[0]?.pages[0]).toBe(84);
  expect(new Set(stub.runs[0].pages).size).toBe(120);
});

test("a page with nothing yet offers to convert it; Stop only while converting", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeVisible();
  await page.getByRole("region", { name: "Documents" }).locator(".doc", { hasText: "Rough paths" }).click();
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Convert this page" }).click();
  await expect.poll(() => stub.runs).toEqual([{ pages: [1] }]);
});

test("a streaming page shows its text without the model's boxes", async ({ page }) => {
  const stub = defaultStub();
  stub.events.a1 = [
    { kind: "state", total: 3, done: [1], pending: [], running: [2], failed: [] },
    { kind: "tokens", page: 2, text: "![page_number](910,33,925,46) 3\n\n![title](80,60,500,80) Results\n\n![text](80,90,500,120) The loss is $x^2$." },
  ];
  await stubApi(page, stub);
  await page.goto("/");
  await page.getByRole("button", { name: "Next page" }).click();
  const md = page.getByRole("document", { name: "Markdown" });
  await expect(md).toContainText("The loss is");
  await expect(md).not.toContainText("page_number");
  await expect(md.locator("img")).toHaveCount(0);
  await expect(page.locator(".sheet.md .waiting")).toBeHidden();
});

test("queued and starting pages show a clean waiting state instead of raw PDF text", async ({ page }) => {
  const stub = defaultStub();
  stub.events.a1 = [
    { kind: "state", total: 3, done: [1], pending: [3], running: [2], failed: [] },
    { kind: "tokens", page: 2, text: '<div data-bbox="10 10 20 20" data-label="Page-Header">2</div>' },
  ];
  await stubApi(page, stub);
  await page.goto("/");

  // Running page with only hidden header markup keeps showing the converting state.
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.locator(".sheet.md .waiting")).toBeVisible();
  await expect(page.locator(".sheet.md .waiting")).toHaveText("Converting page 2…");
  await expect(page.getByLabel("Temporary PDF text")).toHaveCount(0);

  // Pending page shows Queued… (no raw PDF text preview).
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.locator(".sheet.md .waiting")).toBeVisible();
  await expect(page.locator(".sheet.md .waiting")).toHaveText("Queued…");
  await expect(page.getByLabel("Temporary PDF text")).toHaveCount(0);
});

test("pointing at a block rings where it is on the PDF", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");
  await expect(page.locator(".pdfViewer .page canvas").first()).toBeVisible();
  const block = page.locator(".markdown [data-box]").first();
  const bb = (await block.boundingBox())!;
  await block.hover({ position: { x: bb.width * 0.8, y: bb.height / 2 } });
  const ring = page.locator(".ring");
  await expect(ring).toBeVisible();
  const r = (await ring.boundingBox())!;
  const sheet = (await page.locator(".pdfViewer .page").first().boundingBox())!;
  // Round 80–920 across and 60–110 down, out of 1000 of the page.
  expect(Math.abs(r.x + r.width / 2 - (sheet.x + 0.5 * sheet.width))).toBeLessThan(4);
  expect(Math.abs(r.y + r.height / 2 - (sheet.y + 0.085 * sheet.height))).toBeLessThan(4);
  expect(Math.abs(r.width - 0.84 * sheet.width)).toBeLessThan(16);
  await page.mouse.move(5, 450);
  await expect(ring).toHaveCount(0);
});

test("editing a page keeps the edit; running it again asks first", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.goto("/");
  // Double-clicking a block also opens the editor.
  const first = page.getByRole("document", { name: "Markdown" }).locator("[data-line]").first();
  const fb = (await first.boundingBox())!;
  await first.dblclick({ position: { x: fb.width * 0.8, y: fb.height / 2 } });
  const editor = page.getByRole("textbox", { name: "Markdown of page 1" });
  await expect(editor).toBeFocused();
  await editor.fill("# Fixed\n\n$y = x^2$");
  await page.getByRole("button", { name: "Done editing" }).click();
  await expect.poll(() => stub.edits).toEqual([{ doc: "a1", page: 1, md: "# Fixed\n\n$y = x^2$" }]);
  const md = page.getByRole("document", { name: "Markdown" });
  await expect(md.locator("h1")).toHaveText("Fixed");
  await expect(page.getByRole("button", { name: "Back to the OCR" })).toBeVisible();

  // Run asks before replacing the edit; Cancel runs nothing.
  await page.getByRole("button", { name: "Run", exact: true }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText("Replace your edit of page 1?");
  await dialog.getByRole("button", { name: "Cancel" }).click();

  // Back to the OCR, after asking.
  await page.getByRole("button", { name: "Back to the OCR" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard" }).click();
  await expect.poll(() => stub.edits.at(-1)).toEqual({ doc: "a1", page: 1, md: null });
  // The cancelled Run never reached the server.
  expect(stub.runs).toEqual([]);
});

test("the documents are the queue: converting first, failures counted, Stop each", async ({ page }) => {
  const stub = defaultStub();
  stub.docs[2] = { ...stub.docs[2], running: true, failed: 2 };
  await stubApi(page, stub);
  await page.goto("/");
  const docs = page.getByRole("region", { name: "Documents" });
  await expect(docs.locator(".doc")).toHaveText([/Stochastic/, /Rough paths/, /Measure theory/]);
  await expect(docs.getByRole("img", { name: "2 failed" })).toHaveAttribute("title", "2 pages failed");
  await docs.locator("li", { hasText: "Rough paths" }).hover();
  await docs.getByRole("button", { name: "Stop Rough paths.pdf" }).click();
  await expect.poll(() => stub.stops).toEqual(["c3"]);
});

test("saving again asks to replace the note; the toast opens it in Orchid", async ({ page }) => {
  const stub = defaultStub();
  const saved = savedAs("/Users/hb/vault/Stochastic calculus notes.md");
  stub.saveAnswer = (b) => (b.mode ? { status: 200, body: saved } : { status: 409, body: { kind: "saved", message: "Stochastic calculus notes.md" } });
  await stubApi(page, stub);
  await page.goto("/");
  await page.getByRole("button", { name: "Save to notes" }).click();
  const dialog = page.getByRole("alertdialog");
  await expect(dialog).toContainText("Replace Stochastic calculus notes.md?");
  await dialog.getByRole("button", { name: "Replace" }).click();
  const toast = page.getByRole("status").getByRole("link", { name: /Saved\./ });
  await expect(toast).toHaveAttribute("href", saved.openUrl);
  expect(stub.saves).toEqual([{ onlyDone: false }, { onlyDone: false, mode: "replace" }]);
});

test("Model: search by name and select from alphabetical results", async ({ page }) => {
  await stubApi(page, defaultStub());
  await page.goto("/");
  const model = page.getByRole("button", { name: "Model" });
  await model.click();
  const search = page.getByRole("searchbox", { name: "Search models" });
  const rows = page.getByRole("menuitemradio");
  await expect(search).toBeFocused();
  await expect(rows).toHaveText(["Indra", "LightOnOCR", "OCRia-nano"]);
  await search.fill("missing");
  await expect(page.getByText("No models found")).toBeVisible();
  await search.press("Escape");
  await expect(model).toBeFocused();
  await model.click();
  await expect(search).toHaveValue("");
  await search.fill(" OCR ");
  await expect(rows).toHaveText(["LightOnOCR", "OCRia-nano"]);
  await search.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(model).toHaveText("OCRia-nano");
});

test("Model: a tick menu in the toolbar; a local engine doesn't read again", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.goto("/");
  const model = page.getByRole("button", { name: "Model" });
  await expect(model).toHaveText("LightOnOCR");
  await expect(page.getByRole("button", { name: "Read again" })).toBeVisible();
  await model.click();
  const menu = page.getByRole("menu", { name: "Model" });
  await expect(menu.getByRole("menuitemradio", { name: "LightOnOCR" })).toHaveAttribute("aria-checked", "true");
  await expect(menu.getByRole("menuitemradio", { name: "OCRia-nano" })).toBeVisible();
  await menu.getByRole("menuitemradio", { name: "OCRia-nano" }).click();
  await expect(menu).toHaveCount(0);
  await expect(model).toHaveText("OCRia-nano");
  expect(stub.engine).toBe("ocria");
  // A local engine reads a page the same way every time.
  await expect(page.getByRole("button", { name: "Read again" })).toHaveCount(0);
});

test("the page count takes a page number; Save follows a range; ⌘S saves", async ({ page }) => {
  const stub = defaultStub();
  await stubApi(page, stub);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");
  await expect(page.locator(".pdfViewer .page canvas").first()).toBeVisible();
  // The tab shows the converting document's count.
  await expect(page).toHaveTitle("1/3 · Stochastic calculus notes");

  await page.getByTitle("Go to page", { exact: true }).click();
  const field = page.getByRole("textbox", { name: "Go to page" });
  await expect(field).toBeFocused();
  await field.fill("9");
  await expect(page.locator("label", { has: field })).toHaveAttribute("aria-invalid", "true");
  await field.fill("3");
  await field.press("Enter");
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 3 of 3");
  await page.getByTitle("Go to page", { exact: true }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByTitle("Go to page", { exact: true })).toHaveText("Page 3 of 3");

  // ⌘S saves the document (not the browser's Save Page As).
  await page.keyboard.press("Meta+s");
  await expect.poll(() => stub.saves).toEqual([{ onlyDone: false }]);

  // With the Pages choice on a range, Save makes a note of just those pages.
  await page.getByRole("button", { name: "Pages", exact: true }).click();
  await page.getByRole("menuitemradio", { name: "Range" }).click();
  await page.getByRole("textbox", { name: "Range" }).fill("1-2");
  await page.keyboard.press("Escape");
  const save = page.getByRole("button", { name: "Save to notes" });
  await expect(save).toHaveAttribute("data-tip", "Save pages 1–2 to notes ⌘S");
  await save.click();
  await expect.poll(() => stub.saves.at(-1)).toEqual({ onlyDone: false, pages: [1, 2] });
});

test("a done page reads again, opens its editor where it was read, and the PDF finds its blocks", async ({ page }) => {
  const stub = defaultStub();
  const long = Array.from({ length: 40 }, (_, i) => `Paragraph ${i} of the page.`).join("\n\n");
  stub.pages.a1 = [{ ...stub.pages.a1[0], md: long, boxes: [{ line: 0, end: 1, box: [80, 60, 920, 110] }, { line: 60, end: 61, box: [80, 600, 920, 640] }] }];
  await stubApi(page, stub);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/");
  await expect(page.locator(".pdfViewer .page canvas").first()).toBeVisible();
  const md = page.getByRole("document", { name: "Markdown" });
  await expect(md.locator("p").first()).toHaveText("Paragraph 0 of the page.");

  // A click on the PDF brings the block from there into view, marked.
  const sheet = (await page.locator(".pdfViewer .page").first().boundingBox())!;
  await page.mouse.click(sheet.x + sheet.width / 4, sheet.y + 0.62 * sheet.height);
  const found = md.locator('[data-line="60"]');
  await expect(found).toHaveClass(/found/);
  await expect(found).toBeInViewport();

  // Double-clicking a block opens the editor at it, not the top.
  const fb = (await found.boundingBox())!;
  await found.dblclick({ position: { x: fb.width * 0.8, y: fb.height / 2 } });
  const editor = page.getByRole("textbox", { name: "Markdown of page 1" });
  await expect(editor).toBeFocused();
  const caretLine = await editor.evaluate((t: HTMLTextAreaElement) => t.value.slice(0, t.selectionStart).split("\n").length - 1);
  expect(caretLine).toBeGreaterThan(40);
  expect(await editor.evaluate((t) => t.scrollTop)).toBeGreaterThan(0);
  await page.keyboard.press("Escape");

  // Read again asks the server to read the page again.
  await page.getByRole("button", { name: "Read again" }).click();
  await expect.poll(() => stub.runs.at(-1)).toEqual({ pages: [1], again: true });
});

test("a book loads nearby results and copies pages outside the visible window", async ({ page }) => {
  const stub = defaultStub();
  stub.files.c3 = blankPdf(120);
  stub.docs[2].done = 120;
  stub.pages.c3 = Array.from({ length: 120 }, (_, i) => ({ ...stub.pages.a1[0], page: i + 1, md: `Section ${i + 1}` }));
  await stubApi(page, stub);
  await page.addInitScript(() => {
    localStorage.setItem("aster:place", JSON.stringify({ doc: "c3", pages: { c3: 50 } }));
    Object.defineProperty(navigator, "clipboard", { value: { writeText: async (text: string) => localStorage.setItem("copied", text) } });
  });
  const reads: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith("/api/docs/c3/pages")) reads.push(path);
  });
  await page.goto("/");
  await expect(page.locator(".markdown")).toHaveText("Section 50");
  await expect.poll(() => reads.slice().sort()).toEqual([49, 50, 51].map((n) => `/api/docs/c3/pages/${n}`));
  await page.getByRole("button", { name: "Copy all markdown" }).click();
  await expect.poll(() => page.evaluate(() => localStorage.getItem("copied"))).toBe(stub.pages.c3.map((p) => p.md).join("\n\n") + "\n");
});

test("opening a document converted with another model shows its model badge and switches automatically", async ({ page }) => {
  const stub = defaultStub();
  stub.docs[0].running = false;
  stub.events.a1 = [];
  stub.docs[1] = {
    ...stub.docs[1],
    done: 0,
    conversions: [{ engine: "ocria", done: 41 }],
  };
  stub.pages.b2 = [];
  await stubApi(page, stub);
  await page.route("**/api/engine", async (route) => {
    stub.engine = (route.request().postDataJSON() as { engine: string }).engine;
    if (stub.engine === "ocria") {
      stub.docs[1] = { ...stub.docs[1], done: 41 };
      stub.pages.b2 = [{ ...stub.pages.a1[0], page: 1, md: "# Converted by OCRia", engine: "ocria" }];
    }
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(stub.status) });
  });
  await page.goto("/");

  // Sidebar displays the saved conversion and model even while LightOnOCR is active.
  const row = page.getByRole("region", { name: "Documents" }).locator(".doc", { hasText: "Measure theory" });
  await expect(row).toContainText("41/41");
  await expect(row).toContainText("OCRia-nano");

  // Clicking the document automatically switches to OCRia-nano and shows its pages + badge.
  await row.click();
  await expect(page.getByRole("button", { name: "Model" })).toHaveText("OCRia-nano");
  await expect(page.getByRole("document", { name: "Markdown" })).toContainText("Converted by OCRia");
  await expect(page.getByRole("region", { name: "This page" }).locator(".model-tag")).toHaveText("OCRia-nano");
});
