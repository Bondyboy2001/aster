import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "e2e",
  testMatch: /benchmark\.spec\.ts/,
  timeout: 30_000,
  use: { channel: "chrome", baseURL: "http://localhost:7070", viewport: { width: 1450, height: 890 } },
});
