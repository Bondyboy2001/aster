import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "@playwright/test";

const [base, folder] = process.argv.slice(2);
const docs = await (await fetch(base + "/api/docs")).json();
const browser = await chromium.launch({ channel: "chrome" });

async function measure({ id, pages: n, done }) {
  assert.equal(done, n);
  const page = await browser.newPage();
  const session = await page.context().newCDPSession(page);
  const heap = async () => {
    await session.send("HeapProfiler.collectGarbage");
    return (await session.send("Runtime.getHeapUsage")).usedSize;
  };
  const visible = (p) => page.locator(".md h1").filter({ hasText: `Section ${p} of ${n}` }).waitFor({ timeout: 5000 });

  await page.goto(base);
  const doc = page.locator(`button.doc[title="book${n}.pdf"]`).first();
  await doc.waitFor({ timeout: 5000 });
  await page.waitForTimeout(600);
  await page.evaluate(() => performance.clearResourceTimings());
  const initial = await heap();
  const start = performance.now();
  await doc.click();
  await visible(1);
  const open = Math.round(performance.now() - start);
  await page.waitForTimeout(600);
  const bytes = await page.evaluate(() => performance.getEntriesByType("resource")
    .filter((r) => /\/api\/docs\/[^/]+\/(pages|index)/.test(r.name))
    .reduce((s, r) => s + r.decodedBodySize, 0));
  const memory = await heap() - initial;
  const original = process.env.ASTER_ORIGINAL_READER === "1";
  // Record DOM readiness in Chrome independently of Playwright's locator retry interval.
  if (!original) await page.evaluate((size) => {
    performance.setResourceTimingBufferSize(2000);
    window.navigationSamples = [];
    let inputTime;
    document.addEventListener("input", (event) => {
      if (event.target.getAttribute("aria-label") === "Go to page") inputTime = performance.now();
    }, true);
    document.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" || event.target.getAttribute("aria-label") !== "Go to page") return;
      const target = Number(event.target.value);
      const start = performance.now();
      const observer = new MutationObserver(() => {
        if (document.querySelector(".md h1")?.textContent !== `Section ${target} of ${size}`) return;
        observer.disconnect();
        const ready = performance.now();
        const entry = performance.getEntriesByType("resource").findLast(r => r.name.endsWith("/pages/" + target) && r.startTime >= inputTime);
        window.navigationSamples.push({
          target,
          domMs: +(ready - start).toFixed(2),
          inputMs: +(ready - inputTime).toFixed(2),
          responseMs: entry ? +(entry.responseEnd - start).toFixed(2) : null,
        });
      });
      observer.observe(document.body, { childList: true, subtree: true, characterData: true });
    }, true);
  }, n);
  const jumps = [];
  const targets = [n, n / 2, 10, 11, 12, 13, 14, 15, ...Array.from({ length: original ? 0 : 12 }, (_, i) => Math.floor(n * ((i * 37 + 69) % 100) / 100) + 1)];
  for (const p of targets) {
    await page.locator("button.count").click();
    const go = page.getByLabel("Go to page", { exact: true });
    if (process.env.ASTER_TYPED_JUMPS === "1") {
      await go.pressSequentially(String(p), { delay: 50 });
    } else {
      await go.fill(String(p));
    }
    const t = performance.now();
    await go.press("Enter");
    await visible(p);
    jumps.push(Math.round(performance.now() - t));
    if (!original && p === 15) await page.waitForFunction(() => performance.getEntriesByType("resource").some(r => r.name.endsWith("/pages/18")), null, { timeout: 5000 });
  }

  const navigation = original ? undefined : await page.evaluate(() => window.navigationSamples);
  if (!original) assert.deepEqual(navigation.map(s => s.target), targets);

  async function save(pages) {
    const t = performance.now();
    const res = await fetch(`${base}/api/docs/${id}/save`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ pages, folder: folder + "/notes", onlyDone: false }),
    });
    if (!res.ok) throw Error(await res.text());
    const { path } = await res.json();
    const elapsed = Math.round(performance.now() - t);
    const text = await readFile(path, "utf8");
    const [from, to] = pages ?? [1, n];
    assert.deepEqual([...text.matchAll(/^# Section (\d+) of /gm)].map((m) => Number(m[1])),
      Array.from({ length: to - from + 1 }, (_, i) => from + i));
    return elapsed;
  }
  console.log(JSON.stringify({ n, open, bytes, memory, jumps: jumps.slice(0, 8), extraJumps: jumps.slice(8), navigation, chapter: await save([11, 20]), book: await save() }));
  await page.close();
}

try {
  const books = docs.filter((d) => d.pages !== 3).sort((a, b) => a.pages - b.pages);
  assert.deepEqual(books.map((d) => d.pages), [100, 500, 1000]);
  for (const book of books) await measure(book);
} finally {
  await browser.close();
}
