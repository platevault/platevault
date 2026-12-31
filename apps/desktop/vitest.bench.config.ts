// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// CodSpeed benchmark run: `pnpm exec vitest bench -c vitest.bench.config.ts`.
// Kept apart from vitest.config.ts so the CodSpeed plugin and the `*.bench.ts`
// files never take part in `vitest run`, and no test selection changes.

import codspeedPlugin from '@codspeed/vitest-plugin';
import { resolve } from 'path';
import { defineConfig } from 'vitest/config';
import { paraglideSingleModule } from '../../scripts/vitest-paraglide-single-module.mjs';

export default defineConfig({
  plugins: [paraglideSingleModule(), codspeedPlugin()],
  resolve: {
    alias: {
      '@/bindings/library-index': resolve(__dirname, '../desktop-ui/src/api/generated/library-index.ts'),
      '@': resolve(__dirname, './src'),
    },
  },
  test: {
    // Compiles the generated Paraglide catalogue that `@/lib/i18n` imports.
    globalSetup: ['./vitest.globalSetup.ts'],
    benchmark: {
      include: ['src/**/*.bench.ts'],
    },
  },
});
