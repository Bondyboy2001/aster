import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { chromium } from "@playwright/test";

const [base, id, home] = process.argv.slice(2);
assert.equal(new URL(base).hostname, "127.0.0.1");
const browser = await chromium.launch({ channel: "chrome" });
const page = await browser.newPage();
const errors = [];
page.on("pageerror", (e) => {
  errors.push(e.message);
  console.error(e.message);
});
page.setDefaultTimeout(9000);
const api = async (path, body, method = "PUT") => {
  const res = await fetch(
    base + "/api/docs/" + id + path,
    body ? { method, body: JSON.stringify(body), headers: { "Content-Type": "application/json" } } : {},
  );
  assert.ok(res.ok, await res.clone().text());
  return res.json();
};
const button = (name) => page.getByRole("button", { name, exact: true });
const timings = {};
async function measure(name, fn) {
  const start = performance.now();
  await fn();
  timings[name] = Math.round(performance.now() - start);
}
const open = async () => {
  await page.locator(".pdfViewer .page canvas").first().waitFor();
  await page.keyboard.press("ControlOrMeta+f");
};
try {
  if (process.env.ASTER_TEST_MAIN) {
    const change = await fetch(base + "/api/engine", {
      method:"POST", headers:{"Content-Type":"application/json"}, body:JSON.stringify({engine:"chandra"})
    });
    assert.ok(change.ok);
  }
  await page.addInitScript(() => {
    document.addEventListener("click", (event) => {
      const label = event.target.closest("button")?.textContent.trim();
      if (!["Convert", "Convert 4 pages"].includes(label)) return;
      const start = performance.now();
      const observer = new MutationObserver(() => {
        const dialog = document.querySelector("dialog[open]");
        if (label === "Convert" && dialog?.querySelector('[aria-label="Conversion preset"]') && dialog.innerText.includes("Convert 4 pages")) {
          window.presetReady = performance.now() - start;
          observer.disconnect();
        }
        if (label !== "Convert" && document.querySelector('[aria-label="Temporary PDF text"]')) {
          window.previewReady = performance.now() - start;
          observer.disconnect();
        }
      });
      observer.observe(document, {childList:true, subtree:true, characterData:true});
    }, true);
  });
  let previewReleased = false;
  page.on("response", response => {
    if (response.url() === base + "/api/docs/" + id + "/focus" && response.ok() && response.request().postDataJSON()?.preview) {
      previewReleased = true;
    }
  });
  let delayed = false;
  await page.goto(base);
  if (process.env.ASTER_TEST_SLOW_FIND) {
    await page.locator(".pdfViewer .page canvas").first().waitFor();
    await page.route("**/api/docs/*/pages", async (route) => {
      delayed = true;
      await new Promise((resolve) => setTimeout(resolve, 1000));
      await route.continue();
    }, {times: 1});
  }
  await open();
  assert.equal(await button("Auto").count(), 0);
  await measure("presetMs", async () => {
    await button("Convert").click();
    const preset = page.getByLabel("Conversion preset");
    assert.equal(await preset.inputValue(), "quality");
    if (!process.env.ASTER_TEST_CHANDRA) await preset.selectOption("fast");
    await button("Convert 4 pages").waitFor();
  });
  if (process.env.ASTER_TEST_SLOW_FIND) assert.ok(delayed);
  timings.presetReadyMs = await page.evaluate(() => window.presetReady);
  await measure("singleModelMs", async () => {
    const start = performance.now();
    await button("Convert 4 pages").click();
    if (process.env.ASTER_TEST_ORIGINAL) {
      await page.getByText("Finished · 4 pages converted").waitFor();
    } else {
      await page.locator("dialog[open]").waitFor({ state: "hidden" });
      timings.dismissMs = Math.round(performance.now() - start);
      const preview = page.getByLabel("Temporary PDF text");
      await preview.waitFor();
      assert.match(await preview.innerText(), /before conversion begins/);
      timings.previewMs = Math.round(performance.now() - start);
      timings.previewReadyMs = await page.evaluate(() => window.previewReady);
      assert.equal(await api("/pages/1"), null);
      if (process.env.ASTER_TEST_CLOSE) await page.close();
      while ((await api("/pages")).length !== 4) {
        if (performance.now() - start > 9000) throw Error("Conversion stalled");
        await new Promise((resolve) => setTimeout(resolve, 20));
      }
      if (!page.isClosed()) {
        await preview.waitFor({state:"hidden"});
        assert.ok(previewReleased, "Preview must release the OCR queue");
      }
    }
  });
  const model = process.env.ASTER_TEST_CHANDRA ? "chandra" : "surya";
  assert.deepEqual(await api("/choices"), process.env.ASTER_TEST_MAIN ? {} : { 1: model, 2: model, 3: model, 4: model });
  if (model === "chandra") {
    assert.deepEqual(errors, []);
    console.log(JSON.stringify(timings));
  } else {
    if (!process.env.ASTER_TEST_ORIGINAL) await open();
    const first = await api("/pages/1");
    await button("Compare").click();
    await measure("compare", async () => {
      await button("Read alternative").click();
      await button("Use Chandra").waitFor();
    });
    await button("Use Chandra").click();
    await page.locator("dialog[open]").waitFor({ state: "hidden" });
    await page.reload();
    await open();
    assert.equal((await api("/choices"))[1], "chandra");
    const kept = await api("/pages/1");
    assert.notEqual(first.figBase, kept.figBase);
    await button("Region").click();
    const canvas = page.locator("dialog[open] canvas");
    await button("Find").isEnabled();
    await page.waitForFunction(() => document.querySelector("dialog canvas")?.width === 1100);
    await page.locator("dialog[open] select:enabled").waitFor();
    const rect = await canvas.boundingBox();
    await page.mouse.move(rect.x + 10, rect.y + 12);
    await page.mouse.down();
    await page.mouse.move(rect.x + rect.width * 0.8, rect.y + rect.height * 0.3);
    await page.mouse.up();
    await measure("region", async () => {
      await button("Read selection").click();
      await button("Copy Markdown").waitFor();
    });
    assert.deepEqual(await api("/pages/1"), kept);
    await button("Close tools").click();
    const md = ["# Start\n\n```python\ndef twice(n):\n```", "```python\nreturn n*2\n```\n\nFinal words", "# Chapter two", "uniquephrase"];
    for (const [i, text] of md.entries()) await api("/pages/" + (i + 1), { md: text });
    await page.reload();
    await open();
    await measure("find", async () => {
      await page.getByLabel("Find in converted pages").fill("uniquephrase");
      await page.locator("dialog[open] .line").waitFor();
      assert.match(await page.locator("dialog[open] .line").innerText(), /^4/);
    });
    await measure("check", async () => {
      await button("Check").click();
      await page.getByText(/4 checked/).waitFor();
    });
    await button("Export").click();
    await page.getByLabel("Join pages 1–2").check();
    await measure("export", async () => {
      await button("Export 2 chapters").click();
      await page.locator("dialog[open] [role=status]").waitFor();
    });
    const dir = home + "/fake-out/";
    const names = (await readdir(dir)).filter((n) => n.endsWith(".md")).sort();
    assert.equal(names.length, 2);
    assert.match(names[0], /First chapter/);
    assert.match(await readFile(dir + names[0], "utf8"), /def twice\(n\):\n    return n\*2\n```\n+Final words/);
    assert.match(await readFile(dir + names[1], "utf8"), /uniquephrase/);
    assert.deepEqual(errors, []);
    console.log(JSON.stringify(timings));
  }
} catch (error) {
  if (!page.isClosed()) console.error((await page.locator("body").innerText()).slice(-900));
  throw error;
} finally {
  await browser.close();
}
