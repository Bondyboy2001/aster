import { test, expect } from "@playwright/test";

test("old study links lead to the same benchmark without a picker", async ({ page }) => {
  for (const study of ["controlled", "legacy", "published"]) {
    await page.goto("/?study=" + study + "#benchmark");
    await expect(page.getByRole("heading", { name: "Paper + textbook" })).toBeVisible();
    await expect(page.getByRole("combobox")).toHaveCount(0);
    await expect(page.getByRole("row")).toHaveCount(13);
  }
});

test("custom run grades reference pages and keeps them on reload", async ({ page }) => {
  let requests = 0;
  await page.route("**/api/docs/*/benchmark", async (route) => {
    requests++;
    const { pages } = route.request().postDataJSON();
    await route.fulfill({
      json: pages.map((p: number) => ({ page: p, md: "# Text", ms: 80, truncated: false, boxes: [] })),
    });
  });
  await page.goto("/#benchmark");
  const btn = (name: string) => page.getByRole("button", { name, exact: true });
  await btn("New run").click();
  await page.getByLabel("Source PDF").selectOption("study");
  await page.getByLabel("Pages or ranges").fill("1");
  await page.getByLabel("Repeated passes").selectOption({ index: 1 });
  const selected = await page.getByRole("group", { name: "Connected models" }).getByRole("checkbox", { checked: true }).count();
  expect(selected).toBeGreaterThan(0);
  await btn(`Run ${selected} reads`).click();
  await expect(page.getByRole("heading", { name: "My dataset" })).toBeVisible({ timeout: 15000 });
  expect(requests).toBe(selected);
  await btn("Compare").click();
  await expect(page.locator(".inspect ins").first()).toBeVisible();
  await page.reload();
  await btn("New run").click();
  await btn("Review last run").click();
  await btn("← Back to benchmark").click();
  await expect(page.getByRole("row")).toHaveCount(13);
});

test("inspect consecutive published pages and export the chapters", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto("/#benchmark");
  await expect(page.getByRole("heading", { name: "Paper + textbook" })).toBeVisible();

  if (process.env.PAPER_SCREENSHOT) await page.screenshot({ path: process.env.PAPER_SCREENSHOT });
  await page.getByRole("button", { name: "Pages/min" }).click();
  await expect(page.locator("tbody tr").first()).toContainText("pdftotext");
  await page.getByRole("button", { name: "Pages/min" }).click();
  await expect(page.locator("tbody tr").last()).toContainText("pdftotext");
  await page.getByRole("button", { name: "Python", exact: true }).click();
  await expect(page.getByText(/233 listing lines/)).toBeVisible();
  await page.getByRole("button", { name: "Equations", exact: true }).click();
  await expect(page.getByText(/30 equation groups/)).toBeVisible();
  await page.locator("tbody button").first().click();
  await expect(page.locator(".paper canvas").first()).toBeVisible();
  await page.getByRole("button", { name: "Source checks" }).click();
  await expect(page.getByText(/Group 6/)).toBeVisible();
  await page.getByLabel("Source page").selectOption({ index: 20 });
  await expect(page.locator(".output")).toContainText("def histogram(s):");
  await expect(page.locator(".output")).toContainText("return d");
  await page.getByRole("button", { name: "Next page" }).click();
  await expect(page.getByLabel("Source page").locator("option:checked")).toContainText("168");
  await page.getByRole("button", { name: "Show Markdown" }).click();
  const downloaded = page.waitForEvent("download");
  await page.getByRole("button", { name: "Download chapters .md" }).click();
  expect((await downloaded).suggestedFilename()).toContain("Think-Python-17-18");
  await page.getByRole("button", { name: "← Results" }).click();
  await expect(page.getByRole("combobox")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("local converters appear only in Benchmark", async ({ page }) => {
  await page.goto("/#benchmark");
  await expect(page.getByRole("link", { name: "Local", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Local only" }).click();
  await expect(page.locator("tbody tr")).toHaveCount(3);
  for (const name of ["pdftotext", "PDFium", "PyMuPDF4LLM"]) {
    await expect(page.getByRole("button", { name: new RegExp(name) })).toBeVisible();
  }
});
