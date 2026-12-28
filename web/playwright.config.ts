import { defineConfig, devices } from "@playwright/test";

// Two kinds of browser test, both in WebKit:
// - `ui`: the Vite dev server with the API stubbed in the browser (no backend);
// - `smoke`: the real `aster` binary with its fake model
//   (ASTER_FAKE=1), started by the test itself; skipped until it's built.
// E2E_PORT moves the dev server (another checkout may be using it).
const port = Number(process.env.E2E_PORT ?? 5174);

export default defineConfig({
  testDir: "e2e",
  fullyParallel: true,
  reporter: "list",
  timeout: 60_000,
  expect: { timeout: 10_000 },
  projects: [
    { name: "ui", testMatch: /ui\.spec\.ts/, use: { ...devices["Desktop Safari"], baseURL: `http://localhost:${port}` } },
    { name: "smoke", testMatch: /smoke\.spec\.ts/, use: { ...devices["Desktop Safari"] } },
  ],
  webServer: { command: `npm run dev -- --port ${port} --strictPort`, port, reuseExistingServer: true },
});
