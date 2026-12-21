import { defineConfig, mergeConfig } from "vitest/config"
import viteConfig from "./vite.config"
import { paraglideSingleModule } from "../../scripts/vitest-paraglide-single-module.mjs"

// Keep test resolution, generated messages, and CSS on the same package-local Vite config as the app.
export default mergeConfig(
  viteConfig,
  defineConfig({
    // One module for the message catalogue instead of one per message (see the plugin).
    plugins: [paraglideSingleModule()],
    test: {
      environment: "jsdom",
      // One module graph and one jsdom per worker instead of per file: the React, Mantine and message
      // catalogue imports are loaded once. Specs clean up through the setup file's `afterEach`.
      isolate: false,
      // Above the setup's 10 s Testing Library wait, so a find that times out reports its own error.
      testTimeout: 20_000,
      globalSetup: ["./vitest.globalSetup.ts"],
      setupFiles: ["./src/test/setup.ts"],
      include: ["src/**/*.test.{ts,tsx}", "scripts/**/*.test.ts"],
    },
  }),
)
