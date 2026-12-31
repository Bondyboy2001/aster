// End to end against the real server and its fake model: upload the 3-page
// maths fixture, Run All, wait for the pages, see KaTeX, Save to a temp folder.
//
// The test starts `target/debug/aster` itself (build it with
// `npm run build` here, then `cargo build` at the repo root, so the UI is
// embedded) with ASTER_FAKE=1 and a throwaway HOME, on ASTER_PORT
// (default 7171, so a real server on 7070 is never touched). It is skipped,
// with the reason, while the binary isn't built.
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));
const BIN = process.env.ASTER_BIN ?? join(ROOT, "target/debug/aster");
const PDF = join(ROOT, "fixtures/maths-3p.pdf");
const PORT = Number(process.env.ASTER_PORT ?? 7171);
const BASE = `http://127.0.0.1:${PORT}`;

let server: ChildProcess | null = null;
let home = "";
let out = "";
let log = "";

/** Wait until the server answers `/api/status`, or give up. */
async function up(ms: number): Promise<boolean> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (server?.exitCode !== null && server?.exitCode !== undefined) return false;
    try {
      if ((await fetch(`${BASE}/api/status`)).ok) return true;
    } catch {
      // Not yet.
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  return false;
}

test.describe("smoke", () => {
  test.skip(!existsSync(BIN), `backend not built yet: ${BIN} is missing (npm run build, then cargo build at the repo root)`);

  test.beforeAll(async () => {
    home = mkdtempSync(join(tmpdir(), "aster-e2e-"));
    out = join(home, "out");
    server = spawn(BIN, [], {
      env: { ...process.env, ASTER_FAKE: "1", ASTER_PORT: String(PORT), HOME: home, ASTER_NO_BROWSER: "1" },
      stdio: ["ignore", "pipe", "pipe"],
    });
    server.stdout?.on("data", (d) => (log += d));
    server.stderr?.on("data", (d) => (log += d));
    if (!(await up(20_000))) throw new Error(`aster didn't answer on ${BASE} (does it honour ASTER_PORT?)\n${log}`);
  });

  test.afterAll(() => {
    server?.kill();
    if (home) rmSync(home, { recursive: true, force: true });
  });

  test("upload, Run All, KaTeX, Save", async ({ page }) => {
    const html = await (await fetch(`${BASE}/`)).text();
    test.skip(!html.includes("Aster"), "the binary was built without web/dist (npm run build, then cargo build)");

    // The output folder: a temp one (the UI no longer sets it).
    const put = await fetch(`${BASE}/api/settings`, { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ outputDir: out }) });
    expect(put.ok).toBe(true);
    // The fake model answers in MinerU's format.
    const engine = await fetch(`${BASE}/api/engine`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ engine: "mineru" }) });
    expect(engine.ok).toBe(true);

    const requests: string[] = [];
    page.on("request", (request) => requests.push(request.url()));
    await page.goto(BASE);
    await expect(page.getByRole("button", { name: "Add PDF" })).toBeVisible();
    expect(requests.filter((url) => /assets\/(DocView-|Benchmark-|pdf[.-])/.test(url))).toEqual([]);

    await page.locator('input[type="file"]').setInputFiles(PDF);
    await expect(page.locator('.doc[aria-current="true"]')).toContainText("maths-3p");
    await expect(page.locator(".pdfViewer .page").first()).toBeVisible();

    await page.getByRole("button", { name: "Pages", exact: true }).click();
    await page.getByRole("menuitemradio", { name: "All" }).click();
    await page.getByRole("button", { name: "Run", exact: true }).click();

    // The server says when all three are done.
    const done = async () => ((await (await fetch(`${BASE}/api/docs`)).json()) as { name: string; done: number }[]).find((d) => d.name.startsWith("maths-3p"))?.done;
    await expect.poll(done, { timeout: 30_000 }).toBe(3);
    await expect(page.getByRole("region", { name: "Documents" }).locator(".doc", { hasText: "maths-3p" })).toContainText("3/3");

    // Some page shows maths through KaTeX.
    let maths = 0;
    for (const n of [1, 2, 3]) {
      if (n > 1) await page.getByRole("button", { name: "Next page" }).click();
      await expect(page.getByTitle("Go to page", { exact: true })).toHaveText(`Page ${n} of 3`);
      maths += await page.locator(".markdown .katex").count();
    }
    expect(maths).toBeGreaterThan(0);

    await page.getByRole("button", { name: /^Save to / }).click();
    // A link: it opens the note in Orchid.
    const toast = page.getByRole("status").getByRole("link", { name: /^Saved\./ });
    await expect(toast).toBeVisible();
    const path = await toast.getAttribute("title");
    expect(path?.startsWith(out)).toBe(true);
    const note = readFileSync(path!, "utf8");
    expect(note).toContain('link: [maths-3p.pdf](.pdf/maths-3p.pdf)');
    expect(note).not.toContain("<!--");
    expect(readdirSync(out)).toContain("maths-3p.md");
  });
});
