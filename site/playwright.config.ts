import { defineConfig, devices } from "@playwright/test";

const PORT = Number(process.env.PORT ?? 4173);

/** E2E tests against the real static export, served under /scrivano like GitHub Pages. */
export default defineConfig({
  testDir: "./tests",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  reporter: "list",
  use: {
    baseURL: `http://localhost:${PORT}`,
    trace: "retain-on-failure",
  },
  projects: [
    { name: "desktop", use: { ...devices["Desktop Chrome"] } },
    { name: "mobile", use: { ...devices["Pixel 7"] } },
  ],
  webServer: {
    command: `node scripts/serve.mjs && serve -l ${PORT} --no-clipboard --no-port-switching serve-root`,
    url: `http://localhost:${PORT}/scrivano/es/`,
    reuseExistingServer: !process.env.CI,
    timeout: 60_000,
  },
});
