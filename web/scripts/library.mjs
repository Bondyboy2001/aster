import { chromium } from "@playwright/test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const [base, a, b] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
const browser = await chromium.launch({ channel: "chrome" });
const page = await browser.newPage();
page.setDefaultTimeout(12000);
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("request", (r) => {
  if (/\/(run|alternative|benchmark)$/.test(r.url()) && r.method() === "POST") errors.push("Unexpected OCR");
});
const btn = (name) => page.getByRole("button", { name, exact: true });
const field = (name) => page.getByLabel(name, { exact: true });
const times = {};
async function measure(key, fn) {
  const start = performance.now();
  await fn();
  times[key] = Math.round(performance.now() - start);
}
async function library() {
  await btn("Library").click();
  await btn("My references").click();
}
try {
  await page.goto(base);
  await page.locator("button.doc").first().waitFor();
  await library();
  for (const id of [a, b]) {
    await field("Reference PDF").selectOption(id);
    await field("Reference page").fill("2");
    await field("Verified Markdown").fill("Chandra example.");
    await btn("Save reference").click();
    await btn("Edit")
      .nth(id === a ? 0 : 1)
      .waitFor();
  }
  await page.reload();
  await library();
  await measure("scoreMs", async () => {
    await btn("Score cached readings").click();
    await page.locator("dialog tbody tr").nth(1).waitFor();
  });
  const rows = await page.locator("dialog tbody tr").allTextContents();
  assert.match(rows[0], /Chandra.*2\/2.*100\.00/);
  assert.match(rows[1], /Surya.*2\/2/);
  await btn("Cache").click();
  await page.getByText(/9 cached readings/).waitFor();
  await btn("Close library").click();
  await page.keyboard.press("ControlOrMeta+f");
  await btn("Export").click();
  await page.locator("dialog select").selectOption(":new");
  await field("Markdown template").fill("{{metadata}}\n# {{title}}\n{{source}} · {{model}} · {{pages}}\n{{content}}\n## Questions");
  await field("Template name").fill("Course");
  await btn("Save template").click();
  await page.locator('dialog option[value="Course"]').waitFor({ state: "attached" });
  await page.reload();
  await page.keyboard.press("ControlOrMeta+f");
  await btn("Export").click();
  await page.locator("dialog select").selectOption("Course");
  await measure("exportMs", async () => {
    await btn("Export one note").click();
    await page.locator("dialog [role=status]").waitFor();
  });
  const path = await page.locator("dialog [role=status]").innerText();
  const text = await readFile(path, "utf8");
  assert.match(text, /\.pdf · chandra.* · 1–4/);
  assert.match(text, /Chandra example\./);
  assert.match(text, /## Questions/);
  await page.keyboard.press("Escape");
  await page.locator("input[type=file]").first().setInputFiles("cloud/fixtures/maths-3p.pdf");
  await page.locator('button.doc[title="maths-3p.pdf"]').first().waitFor();
  await btn("Library").click();
  await btn("Select all").click();
  await field("Start time").fill("2099-12-17T12:00");
  await btn("Schedule batch").click();
  await page
    .locator("dialog")
    .getByText(/3 pages queued/)
    .waitFor();
  await page.locator("dialog").getByRole("button", { name: "Stop", exact: true }).click();
  await page.getByText("Queued and running").waitFor({ state: "hidden" });
  assert.deepEqual(await (await fetch(base + "/api/batch")).json(), []);
  assert.deepEqual(errors, []);
  console.log(JSON.stringify(times));
} catch (e) {
  console.error((await page.locator("body").innerText()).slice(-700), errors);
  throw e;
} finally {
  await browser.close();
}
