import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterEach, describe, expect, it, vi } from "vitest"
import { paraglideSingleModule } from "../../../scripts/vitest-paraglide-single-module.mjs"

const RUNTIME = "import { getLocale, experimentalStaticLocale } from '../runtime.js';"
const HEADER = "/* eslint-disable */\n/** @typedef {import('../runtime.js').LocalizedString} LocalizedString */\n"
const roots: string[] = []

interface Fixture {
  dir: string
  barrel: string
}

/** A catalogue directory shaped like Paraglide's output: messages/_index.js plus one file per message. */
function catalogue(files: Record<string, string>, barrel: string): Fixture {
  const root = mkdtempSync(join(tmpdir(), "pv-paraglide-"))
  roots.push(root)
  const dir = join(root, "paraglide", "messages")
  mkdirSync(dir, { recursive: true })
  for (const [name, body] of Object.entries(files)) writeFileSync(join(dir, name), body)
  writeFileSync(join(dir, "_index.js"), barrel)
  return { dir, barrel: join(dir, "_index.js") }
}

type Load = (this: { addWatchFile: (path: string) => void }, id: string) => Promise<string | null | undefined>

function start(file: string): { result: Promise<string | null | undefined>; watched: string[] } {
  const watched: string[] = []
  const plugin = paraglideSingleModule() as unknown as { load: Load }
  return { result: plugin.load.call({ addWatchFile: (path) => watched.push(path) }, file), watched }
}

const load = async (file: string) => start(file).result

const message = (name: string, helper = "") => `${RUNTIME}\n${helper}export const ${name} = () => "${name}";\n`
const barrelOf = (...names: string[]) => `${HEADER}${names.map((name) => `export * from './${name}.js'\n`).join("")}`

afterEach(() => {
  vi.useRealTimers()
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

describe("paraglideSingleModule", () => {
  it("inlines every message file into one module with one runtime import, and watches each file", async () => {
    const { dir, barrel } = catalogue({ "a.js": message("a"), "b.js": message("b") }, barrelOf("a", "b"))
    const { result, watched } = start(barrel)
    const code = await result
    expect(code).toContain("export const a = ")
    expect(code).toContain("export const b = ")
    expect(code?.match(/^import /gm)).toHaveLength(2)
    expect(watched).toEqual([join(dir, "a.js"), join(dir, "b.js")])
  })

  it("accepts a reserved-word message that Paraglide exports through an alias", async () => {
    const aliased = `${RUNTIME}\nconst delete_ = () => "delete";\nexport { delete_ as delete };\n`
    const { barrel } = catalogue({ "delete.js": aliased }, barrelOf("delete"))
    expect(await load(barrel)).toContain("export { delete_ as delete }")
  })

  it("leaves a message that is named like a binding of the inlined module to Vite", async () => {
    const { barrel } = catalogue({ "registry.js": message("registry") }, barrelOf("registry"))
    expect(await load(barrel)).toBeNull()
  })

  it("leaves two messages that define the same private name to Vite", async () => {
    const helper = "const shared = 1;\n"
    const { barrel } = catalogue({ "a.js": message("a", helper), "b.js": message("b", helper) }, barrelOf("a", "b"))
    expect(await load(barrel)).toBeNull()
  })

  it("leaves a message file with an import it does not know to Vite", async () => {
    const { barrel } = catalogue({ "a.js": `import x from 'x'\n${message("a")}` }, barrelOf("a"))
    expect(await load(barrel)).toBeNull()
  })

  it("leaves a barrel in another format, such as locale modules, to Vite at once", async () => {
    const { barrel } = catalogue({}, `${HEADER}import * as en from './en.js'\nexport const m = { en }\n`)
    // No fake timers: a retry would sleep 200 ms and make this fail the 100 ms bound.
    const started = Date.now()
    expect(await load(barrel)).toBeNull()
    expect(Date.now() - started).toBeLessThan(100)
  })

  it("ignores files that are not the catalogue barrel", async () => {
    expect(await load("/somewhere/else.js")).toBeNull()
  })

  describe("while the catalogue is being rewritten", () => {
    it("waits for an empty file next to a complete one, then serves both", async () => {
      vi.useFakeTimers()
      const { dir, barrel } = catalogue({ "a.js": message("a"), "b.js": "" }, barrelOf("a", "b"))
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(600)
      writeFileSync(join(dir, "b.js"), message("b"))
      await vi.advanceTimersByTimeAsync(400)
      const code = await result
      expect(code).toContain("export const a = ")
      expect(code).toContain("export const b = ")
    })

    it("waits for a file cut inside its export, then serves it", async () => {
      vi.useFakeTimers()
      const { dir, barrel } = catalogue({ "a.js": `${RUNTIME}\nexport const a =` }, barrelOf("a"))
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(400)
      writeFileSync(join(dir, "a.js"), message("a"))
      await vi.advanceTimersByTimeAsync(400)
      expect(await result).toContain('export const a = () => "a";')
    })

    it("waits for a barrel that holds only its comment header, then serves it", async () => {
      vi.useFakeTimers()
      const { dir, barrel } = catalogue({ "a.js": message("a") }, HEADER)
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(400)
      writeFileSync(join(dir, "_index.js"), barrelOf("a"))
      await vi.advanceTimersByTimeAsync(400)
      expect(await result).toContain("export const a = ")
    })

    it("gives up after about 15 s and leaves the barrel to Vite", async () => {
      vi.useFakeTimers()
      const { barrel } = catalogue({ "a.js": "" }, barrelOf("a"))
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(16_000)
      expect(await result).toBeNull()
    })
  })
})
