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

import { readFileSync, statSync } from "node:fs"
import { dirname, resolve } from "node:path"

const BARREL = /[\\/]paraglide[\\/]messages[\\/]_index\.js$/
const KNOWN_IMPORTS = new Set([
  "import * as registry from '../registry.js'",
  "import { getLocale, experimentalStaticLocale } from '../runtime.js';",
])
const TOP_LEVEL_NAME = /^(?:export )?(?:const|let|function|var|class) (\w+)/

// True for a source of blank lines and comments only.
function isCommentOnly(source) {
  return source
    .split("\n")
    .every((line) => /^\s*(\/\/.*|\/\*.*|\*.*)?$/.test(line))
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms))

// Inline every message file the barrel lists. Returns null when the output is not
// a complete, stable catalogue yet: Paraglide rewrites `src/paraglide` at startup
// (the Vite plugin and the globalSetup both compile), and the module graph can be
// crawled while it does. An empty or half-written barrel must never be served.
// Names the inlined module itself binds. A message with one of these names would
// collide, so the plugin leaves the barrel to Vite instead.
const BOUND_NAMES = ["registry", "getLocale", "experimentalStaticLocale"]

function buildBundle(file, addWatchFile) {
  const dir = dirname(file)
  const before = statSync(file).mtimeMs
  const source = readFileSync(file, "utf8")
  const listed = [...source.matchAll(/^export \* from '\.\/([^']+)'/gm)].map((match) => match[1])
  if (listed.length === 0) {
    // A barrel with only its generated comment header is mid-write: look again.
    // Any other content is a format this plugin does not handle (for example
    // locale modules with imports), so leave it to Vite.
    return isCommentOnly(source) ? null : { unsupported: true }
  }
  const parts = []
  const seen = new Set(BOUND_NAMES)
  for (const name of listed) {
    const path = resolve(dir, name)
    addWatchFile(path)
    let defined = false
    const text = readFileSync(path, "utf8")
    const stem = name.replace(/\.js$/, "")
    for (const body of text.split("\n")) {
      if (body.startsWith("import ")) {
        if (!KNOWN_IMPORTS.has(body.trim())) return { unsupported: true }
        continue
      }
      const top = TOP_LEVEL_NAME.exec(body)?.[1]
      if (top) {
        if (seen.has(top)) return { unsupported: true }
        seen.add(top)
        if (top === stem) defined = true
      }
      // Paraglide exports a message with a reserved-word name through an alias.
      if (new RegExp(`^export \\{[^}]*\\bas ${stem}\\b`).test(body)) defined = true
      parts.push(body)
    }
    // Each message file defines the export that carries its own name, and a
    // generated file ends with `;`. A file that fails either is empty or
    // truncated, so wait for the compile to finish.
    if (!defined || !text.trimEnd().endsWith(";")) return null
  }
  if (statSync(file).mtimeMs !== before) return null
  return { code: `${[...KNOWN_IMPORTS].join("\n")}\n${parts.join("\n")}\n` }
}

export function paraglideSingleModule() {
  return {
    name: "pv:paraglide-single-module",
    enforce: "pre",
    async load(id) {
      const file = id.split("?")[0]
      if (!BARREL.test(file)) return null
      // Up to about 15 s for a concurrent compile to finish, then load the barrel normally.
      for (let attempt = 0; attempt < 75; attempt += 1) {
        try {
          const built = buildBundle(file, (path) => this.addWatchFile(path))
          if (built?.unsupported) return null
          if (built) return built.code
        } catch {
          // A file vanished or the barrel is mid-write: wait and look again.
        }
        await sleep(200)
      }
      return null
    },
  }
}
