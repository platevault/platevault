import { defineConfig } from "@playwright/test"

// Layout checks that jsdom cannot make: run `pnpm test:e2e` against the Vite dev server, with the library host mocked in the page.
export default defineConfig({
  testDir: "./e2e",
  use: { baseURL: "http://127.0.0.1:5180", viewport: { width: 1280, height: 800 } },
  webServer: { command: "pnpm dev", url: "http://127.0.0.1:5180", reuseExistingServer: true },
})
