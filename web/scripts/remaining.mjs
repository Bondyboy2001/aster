import { chromium } from "@playwright/test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const [base, id] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
const browser = await chromium.launch({ channel: "chrome" });
const page = await browser.newPage();
page.setDefaultTimeout(8000);
const btn = (name) => page.getByRole("button", { name, exact: true });
const tab = (name) => page.locator("dialog[open]").getByRole("button", { name, exact: true });
const errors = [],
  reads = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("request", (r) => {
  if (r.url().endsWith("/alternative")) reads.push(r.postDataJSON().page);
  if (r.url().endsWith("/run")) errors.push("Unexpected full run");
});
const times = {};
async function measure(key, fn) {
  const start = performance.now();
  await fn();
  times[key] = Math.round(performance.now() - start);
}
async function api(path, body) {
  const r = await fetch(
    base + "/api/docs/" + id + path,
    body ? { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) } : {},
  );
  assert.ok(r.ok, await r.clone().text());
  return r.json();
}
const open = async () => {
  await page.locator(".pdfViewer canvas").first().waitFor();
  await page.keyboard.press("ControlOrMeta+f");
};
try {
  await page.goto(base);
  await btn("Copy this page").waitFor();
  await btn("Library").click();
  const warm = page.getByLabel("Warm the selected model on PDF import");
  await warm.uncheck();
  await page.waitForFunction(async () => !(await (await fetch("/api/prewarm")).json())[0]);
  await tab("Close library").click();
  await open();
  await measure("mapMs", async () => {
    await tab("Check").click();
    await page.getByText(/2 flagged · 2 checked/).waitFor();
    await tab("Page 1 · Review").waitFor();
    await tab("Page 3 · Unread").waitFor();
  });
  await page.getByLabel("Review only").check();
  assert.equal(await tab("Page 3 · Unread").count(), 0);
  await measure("retryMs", async () => {
    await tab("Retry 1 flagged page").click();
    await page.getByText(/1 replaced from 1 checked/).waitFor();
  });
  assert.deepEqual(reads, [1]);
  assert.equal((await api("/pages/2")).md, "Manual $");
  await tab("History").click();
  await page.locator("dialog summary").first().click();
  await page.locator("dialog pre").getByText("Original $").waitFor();
  await measure("restoreMs", async () => {
    await tab("Restore Markdown").click();
    await page.locator("dialog[open]").waitFor({ state: "hidden" });
  });
  assert.equal((await api("/pages/1")).md, "Original $");
  await open();
  assert.equal(await tab("Auto").count(), 0);
  await tab("Convert").click();
  const preset = page.getByLabel("Conversion preset");
  for (const value of ["fast", "quality", "economy"]) {
    await preset.selectOption(value);
    await tab("Convert 1 page").waitFor();
  }
  await tab("PDF text").click();
  await measure("extractMs", async () => {
    await tab("Use PDF text for 1 page").click();
    await page.getByText(/Saved PDF text for 1 page/).waitFor();
  });
  assert.deepEqual(reads, [1]);
  assert.match((await api("/pages/3")).md, /ordinary prose/);
  for (const n of [1, 2, 3]) await api("/pages/" + n, { md: "Repeated header\n\nBody " + n + "\n\nRepeated footer" });
  await page.reload();
  await open();
  await tab("Export").click();
  await page.getByLabel(/Link each page/).check();
  await page.getByLabel(/Remove repeated/).check();
  await measure("exportMs", async () => {
    await tab("Export one note").click();
    await page.locator("dialog [role=status]").waitFor();
  });
  const md = await readFile(await page.locator("dialog [role=status]").innerText(), "utf8");
  assert.doesNotMatch(md, /Repeated (header|footer)/);
  assert.deepEqual(
    [...md.matchAll(/#page=(\d+)/g)].map((m) => m[1]),
    ["1", "2", "3"],
  );
  assert.match((await api("/pages/1")).md, /Repeated header/);
  assert.deepEqual(errors, []);
  console.log(JSON.stringify(times));
} catch (e) {
  console.error((await page.locator("body").innerText()).slice(0, 950), errors);
  throw e;
} finally {
  await browser.close();
}
