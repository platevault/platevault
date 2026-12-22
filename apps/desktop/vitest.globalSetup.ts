// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";

/**
 * Compile the Paraglide message catalogue before any suite loads.
 *
 * `src/paraglide/` is generated and gitignored, and `src/lib/i18n.ts` imports
 * from it, so on a tree that has never compiled it EVERY suite fails at import
 * with `Failed to resolve import "@/paraglide/messages"`.
 *
 * package.json wires a `pretest` hook, which npm/pnpm run for `pnpm test` —
 * but NOT for `pnpm vitest run <file>`, `vitest --watch`, or an IDE runner
 * invoking vitest directly. Those are exactly the commands used to iterate on
 * one spec, so the papercut landed on the narrow inner loop while the
 * full-suite path stayed green.
 *
 * A globalSetup runs once per vitest process regardless of entrypoint, so it
 * covers every one of those paths. `pretest` is left in place: it costs
 * nothing, and it keeps `pnpm test` working if this file is ever removed.
 *
 * This file is the only owner of the compile. It always compiles, so a
 * catalogue edit is never tested against stale messages, and the CI workflow
 * has no compile step of its own: each shard compiles once per vitest run.
 * Under `CI` a failed compile is fatal; locally a failure falls back to the
 * previous output with a warning.
 */
export default function setup(): void {
  const dir = resolve(__dirname, "src/paraglide");

  try {
    execFileSync(
      "pnpm",
      [
        "exec",
        "paraglide-js",
        "compile",
        "--project",
        "./project.inlang",
        "--outdir",
        "./src/paraglide",
        "--strategy",
        "custom-almSettings",
        "preferredLanguage",
        "baseLocale",
        "--emit-ts-declarations",
      ],
      { cwd: __dirname, stdio: "pipe" },
    );
    return;
  } catch (error) {
    // Outside CI, only fatal if the catalogue is genuinely absent. If a
    // previous compile already produced it, a failure here (offline, transient
    // CLI problem) is not worth blocking a test run that would otherwise pass.
    // In CI a stale catalogue must never pass, so every failure is fatal.
    if (!process.env.CI && existsSync(dir)) {
      console.warn(
        `[vitest] paraglide compile failed; reusing the existing ${dir}. ` +
          `Message changes may not be reflected.\n${String(error)}`,
      );
      return;
    }
    throw new Error(
      `Could not compile the Paraglide catalogue (CI=${process.env.CI ?? ""}, output ${dir} ${existsSync(dir) ? "exists but may be stale" : "is absent"}). ` +
        `Every suite that imports '@/paraglide/messages' will fail to load. ` +
        `Run \`pnpm i18n:compile\` in apps/desktop to diagnose.\n${String(error)}`,
    );
  }
}
