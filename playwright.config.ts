import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "tests",
  workers: 1,
  timeout: 15000,
  outputDir: ".test-results",
  use: {
    baseURL: "http://127.0.0.1:1420",
    channel: process.platform === "darwin" ? "chrome" : undefined,
    viewport: { width: 1100, height: 750 },
  },
  webServer: {
    command: "npm run dev -- --host 127.0.0.1",
    url: "http://127.0.0.1:1420",
    reuseExistingServer: false,
  },
});
