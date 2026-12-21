// @vitest-environment node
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
    // Paraglide 2.22 writes `_delete.js` with a private `_delete` and no final semicolon.
    const aliased = `${RUNTIME}\nconst _delete = () => "delete";\nexport { _delete as "delete" }\n`
    const { barrel } = catalogue({ "_delete.js": aliased }, barrelOf("_delete"))
    expect(await load(barrel)).toContain('export { _delete as "delete" }')
  })

  it("waits for an alias export that is cut before its end", async () => {
    vi.useFakeTimers()
    const cut = `${RUNTIME}\nconst _delete = () => "delete";\nexport { _delete as`
    const { dir, barrel } = catalogue({ "_delete.js": cut }, barrelOf("_delete"))
    const { result } = start(barrel)
    await vi.advanceTimersByTimeAsync(400)
    writeFileSync(join(dir, "_delete.js"), `${RUNTIME}\nconst _delete = () => "delete";\nexport { _delete as "delete" };\n`)
    await vi.advanceTimersByTimeAsync(400)
    expect(await result).toContain('"delete" }')
  })

  it("serves a complete message that has a comment after its last semicolon", async () => {
    const { barrel } = catalogue({ "a.js": `${message("a")}// generated\n` }, `/* header */ ${barrelOf("a")}`)
    expect(await load(barrel)).toContain("export const a = ")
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
    vi.useFakeTimers()
    const { barrel } = catalogue({}, `/* header */ import * as en from './en.js'\nexport const m = { en }\n`)
    const { result } = start(barrel)
    // A retry would have scheduled a sleep before this line.
    expect(vi.getTimerCount()).toBe(0)
    expect(await result).toBeNull()
  })

  it("lists every re-export when comments share the line with it", async () => {
    const { barrel } = catalogue(
      { "a.js": message("a"), "b.js": message("b") },
      `${HEADER}/* h */ export * from './a.js' /* note */\nexport * from './b.js'\n`,
    )
    const code = await load(barrel)
    expect(code).toContain("export const a = ")
    expect(code).toContain("export const b = ")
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

    it("waits for a barrel cut inside its opening comment, then serves it", async () => {
      vi.useFakeTimers()
      const { dir, barrel } = catalogue({ "a.js": message("a") }, "/* eslint-disable")
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(400)
      writeFileSync(join(dir, "_index.js"), barrelOf("a"))
      await vi.advanceTimersByTimeAsync(400)
      expect(await result).toContain("export const a = ")
    })

    it("waits for a barrel whose last line is cut, then serves it", async () => {
      vi.useFakeTimers()
      const { dir, barrel } = catalogue({ "a.js": message("a"), "b.js": message("b") }, `${barrelOf("a")}export * from './b`)
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(400)
      writeFileSync(join(dir, "_index.js"), `${barrelOf("a")}export * from './b.js'`)
      await vi.advanceTimersByTimeAsync(400)
      const code = await result
      expect(code).toContain("export const a = ")
      expect(code).toContain("export const b = ")
    })

    it("waits for a message file whose last line opens a comment that is not closed", async () => {
      vi.useFakeTimers()
      const { dir, barrel } = catalogue({ "a.js": `${message("a")}/* generated;` }, barrelOf("a"))
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(400)
      writeFileSync(join(dir, "a.js"), `${message("a")}/* generated */\n`)
      await vi.advanceTimersByTimeAsync(400)
      // The closed comment is in the bundle, so the cut file was not served.
      expect(await result).toContain("/* generated */")
    })

    it("waits when the barrel lists fewer messages than the directory holds, then serves all", async () => {
      vi.useFakeTimers()
      // A write paused right after a complete first line.
      const { dir, barrel } = catalogue({ "a.js": message("a"), "b.js": message("b") }, `${barrelOf("a")}`)
      const { result } = start(barrel)
      await vi.advanceTimersByTimeAsync(600)
      writeFileSync(join(dir, "_index.js"), `${barrelOf("a", "b")}`)
      await vi.advanceTimersByTimeAsync(400)
      const code = await result
      expect(code).toContain("export const a = ")
      expect(code).toContain("export const b = ")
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
      let settled = false
      void result.then(() => {
        settled = true
      })
      await vi.advanceTimersByTimeAsync(14_000)
      expect(settled).toBe(false)
      await vi.advanceTimersByTimeAsync(2_000)
      expect(await result).toBeNull()
    })
  })
})
