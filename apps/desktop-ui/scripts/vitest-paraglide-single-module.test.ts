import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterEach, describe, expect, it } from "vitest"
import { paraglideSingleModule } from "../../../scripts/vitest-paraglide-single-module.mjs"

const RUNTIME = "import { getLocale, experimentalStaticLocale } from '../runtime.js';"
const roots: string[] = []

/** A catalogue directory shaped like Paraglide's output: messages/_index.js plus one file per message. */
function catalogue(files: Record<string, string>, barrel: string): string {
  const root = mkdtempSync(join(tmpdir(), "pv-paraglide-"))
  roots.push(root)
  const dir = join(root, "paraglide", "messages")
  mkdirSync(dir, { recursive: true })
  for (const [name, body] of Object.entries(files)) writeFileSync(join(dir, name), body)
  writeFileSync(join(dir, "_index.js"), barrel)
  return join(dir, "_index.js")
}

async function load(file: string): Promise<string | null | undefined> {
  const watched: string[] = []
  const plugin = paraglideSingleModule() as unknown as {
    load: (this: { addWatchFile: (path: string) => void }, id: string) => Promise<string | null | undefined>
  }
  const code = await plugin.load.call({ addWatchFile: (path) => watched.push(path) }, file)
  if (code) expect(watched.length).toBeGreaterThan(0)
  return code
}

const message = (name: string) => `${RUNTIME}\nexport const ${name} = () => "${name}";\n`

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

describe("paraglideSingleModule", () => {
  it("inlines every message file into one module with one runtime import", async () => {
    const file = catalogue({ "a.js": message("a"), "b.js": message("b") }, "export * from './a.js'\nexport * from './b.js'\n")
    const code = await load(file)
    expect(code).toContain("export const a = ")
    expect(code).toContain("export const b = ")
    expect(code?.match(/^import /gm)).toHaveLength(2)
  })

  it("leaves a message that is named like a binding of the inlined module to Vite", async () => {
    const file = catalogue({ "registry.js": message("registry") }, "export * from './registry.js'\n")
    expect(await load(file)).toBeNull()
  })

  it("leaves two messages that define the same name to Vite", async () => {
    const file = catalogue({ "a.js": message("a"), "b.js": message("a") }, "export * from './a.js'\nexport * from './b.js'\n")
    expect(await load(file)).toBeNull()
  })

  it("leaves a message file with an import it does not know to Vite", async () => {
    const file = catalogue({ "a.js": `import x from 'x'\n${message("a")}` }, "export * from './a.js'\n")
    expect(await load(file)).toBeNull()
  })

  it("leaves a barrel in another format, such as locale modules, to Vite at once", async () => {
    const file = catalogue({}, "import * as en from './en.js'\nexport const m = { en }\n")
    const started = Date.now()
    expect(await load(file)).toBeNull()
    expect(Date.now() - started).toBeLessThan(1000)
  })

  it("does not serve a message file that does not define its own name", async () => {
    const file = catalogue({ "a.js": "" }, "export * from './a.js'\n")
    const started = Date.now()
    expect(await load(file)).toBeNull()
    // It waited for the compile to finish before giving up.
    expect(Date.now() - started).toBeGreaterThan(5000)
  }, 30_000)

  it("ignores files that are not the catalogue barrel", async () => {
    expect(await load("/somewhere/else.js")).toBeNull()
  })
})
