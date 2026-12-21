// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import codspeedPlugin from "@codspeed/vitest-plugin";
import { resolve } from "path";
import { defineConfig } from "vitest/config";
import { paraglideSingleModule } from "../../scripts/vitest-paraglide-single-module.mjs";

/**
 * Benchmarks for CodSpeed (`.github/workflows/codspeed.yml`): the `*.bench.ts`
 * files under `src/`. `vitest run` never loads them, because `vitest.config.ts`
 * only includes `*.test.*` and `*.spec.*`. Run them under Node with
 * `pnpm --filter @astro-plan/desktop bench`.
 *
 * The benchmarks cover pure functions, so they run in Node with no DOM and no
 * setup file. `globalSetup` compiles the Paraglide catalogue that
 * `@/lib/i18n` imports.
 */
export default defineConfig({
  plugins: [paraglideSingleModule(), codspeedPlugin()],
  resolve: {
    alias: {
      "@": resolve(__dirname, "./src"),
    },
  },
  test: {
    environment: "node",
    globalSetup: ["./vitest.globalSetup.ts"],
    include: [],
    benchmark: {
      include: ["src/**/*.bench.ts"],
    },
  },
});
