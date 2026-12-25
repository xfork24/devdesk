import { defineConfig } from "@playwright/test";

const profile = process.env.DEVDESK_E2E_PROFILE ?? "debug";
if (profile !== "debug" && profile !== "release") {
  throw new Error("DEVDESK_E2E_PROFILE must be debug or release");
}
// Every case starts its own formal Host on the formal Web Core (see support/kernel.ts)
// and installs the domain packages it declares; nothing is shared between cases.
export default defineConfig({
  testDir: ".",
  outputDir: "../../target/web/test-results",
  workers: 1,
  // A job log needs a login; annotations name each failed case to everyone.
  reporter: process.env.GITHUB_ACTIONS ? [["list"], ["github"]] : "list",
  timeout: 120000,
  expect: { timeout: 15000 },
  use: {
    actionTimeout: 15000,
    channel: "chromium",
    headless: true,
    viewport: { width: 1440, height: 1000 },
    screenshot: "only-on-failure",
  },
});
