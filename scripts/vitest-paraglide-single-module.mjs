// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Vitest-only Vite plugin: serve Paraglide's generated message barrel
// (`src/paraglide/messages/_index.js`) as ONE module instead of one module per
// message.
//
// Why: the compiled catalogue is one file per message (2,553 in apps/desktop,
// 4,450 in apps/desktop-ui). Every vitest test file runs in a fresh module graph
// and `@/lib/i18n` imports the barrel, so each test file fetched and evaluated
// thousands of tiny modules over the worker's RPC channel. Vitest's own summary
// put 438 s of 734 s worker time in "import" for apps/desktop (idle run, 288
// files). The barrel is the single entry to those files, so inlining them keeps
// the exports, the shared `../runtime.js` locale state and `m.*` unchanged.
//
// Safe fallback: when a message file has any top-level import other than the
// two Paraglide emits today, or a duplicate top-level name, the plugin returns
// null and Vite loads the barrel the normal way.

import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"

const BARREL = /[\\/]paraglide[\\/]messages[\\/]_index\.js$/
const KNOWN_IMPORTS = new Set([
  "import * as registry from '../registry.js'",
  "import { getLocale, experimentalStaticLocale } from '../runtime.js';",
])
const TOP_LEVEL_NAME = /^(?:export )?(?:const|let|function|var|class) (\w+)/

export function paraglideSingleModule() {
  return {
    name: "pv:paraglide-single-module",
    enforce: "pre",
    load(id) {
      const file = id.split("?")[0]
      if (!BARREL.test(file)) return null
      const dir = dirname(file)
      const source = readFileSync(file, "utf8")
      const parts = []
      const seen = new Set()
      for (const line of source.split("\n")) {
        const match = /^export \* from '\.\/([^']+)'/.exec(line)
        if (!match) continue
        for (const body of readFileSync(resolve(dir, match[1]), "utf8").split("\n")) {
          if (body.startsWith("import ")) {
            if (!KNOWN_IMPORTS.has(body.trim())) return null
            continue
          }
          const name = TOP_LEVEL_NAME.exec(body)?.[1]
          if (name) {
            if (seen.has(name)) return null
            seen.add(name)
          }
          parts.push(body)
        }
      }
      return `${[...KNOWN_IMPORTS].join("\n")}\n${parts.join("\n")}\n`
    },
  }
}
