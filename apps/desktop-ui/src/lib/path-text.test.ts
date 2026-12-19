import { readdirSync, readFileSync, statSync } from "node:fs"
import { join, relative } from "node:path"
import { afterEach, describe, expect, it } from "vitest"
import { setLocale } from "@/app/preferences"
import type { NativePathWire } from "@/api/ipc"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { pathText } from "./path-text"

const unix = (...payload: number[]): NativePathWire => ({ encoding: "unix-bytes", payload, display: new TextDecoder("utf-8", { ignoreBOM: true }).decode(new Uint8Array(payload)) })
const windows = (...payload: number[]): NativePathWire => ({
  encoding: "windows-utf16",
  payload,
  display: String.fromCharCode(...payload).replace(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g, "\uFFFD"),
})
const ascii = (text: string) => [...text].map((c) => c.charCodeAt(0))

// A seeded generator (mulberry32), so a failure replays.
const generator = (seed: number) => () => {
  seed = (seed + 0x6d2b79f5) | 0
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}

afterEach(() => setLocale(DEFAULT_LOCALE))

describe("pathText", () => {
  it("leaves an ordinary path as it is", () => {
    expect(pathText(unix(...ascii("/data/M31/light_001.fits")))).toBe("/data/M31/light_001.fits")
    expect(pathText(windows(...ascii("C:\\Data\\M31\\light_001.fits")))).toBe("C:\\Data\\M31\\light_001.fits")
  })

  it("reads an invalid byte, a lone surrogate, a literal escape and a byte-order mark apart", () => {
    expect(pathText(unix(0x2f, 0xfe))).toBe("/\\xFE")
    expect(pathText(unix(0x2f, ...ascii("\\xFE")))).toBe("/\\\\xFE")
    expect(pathText(unix(0x2f, 0xef, 0xbb, 0xbf, 0xfe))).toBe("/\\u{FEFF}\\xFE")
    expect(pathText(windows(0x43, 0x3a, 0x5c, 0xd800))).toBe("C:\\\\\\u{D800}")
    expect(pathText(windows(0x43, 0x3a, 0x5c, ...ascii("u{D800}")))).toBe("C:\\\\u{D800}")
  })

  for (const [name, make, alphabet] of [
    ["Unix bytes", unix, [0x2f, 0x5c, 0x78, 0x75, 0x46, 0x45, 0xfe, 0xff, 0xef, 0xbb, 0xbf, 0xed, 0xa0, 0x80, 0xc2, 0xa9, 0x0a, 0xe2, 0x80, 0x8b, 0xf0, 0x9f, 0x98, 0x80].map((b) => [b]).concat([ascii("\\xFE"), ascii("\\xFF"), ascii("\\u{FEFF}"), ascii("\\\\"), ascii("\\u{D800}"), [0xef, 0xbb, 0xbf, 0xfe], [0xf0, 0x9f, 0x98, 0x80]])],
    ["UTF-16 units", windows, [0x2f, 0x5c, 0x75, 0x7b, 0x7d, 0x46, 0x45, 0x44, 0x38, 0x30, 0x41, 0xd800, 0xd801, 0xdc00, 0xdfff, 0xfeff, 0x200b, 0x0a, 0xfffd, 0xd83d, 0xde00].map((u) => [u]).concat([ascii("\\u{D800}"), ascii("\\\\u"), ascii("\\u{FEFF}"), [0x5c, 0x5c], [0x5c, 0xd800]])],
  ] as const) {
    it.each(["en-GB", "pt-BR"] as const)(`${name}: different native paths never read the same, in %s`, (locale) => {
      setLocale(locale)
      const random = generator(2396)
      const seen = new Map<string, string>()
      let collisions = 0
      for (let i = 0; i < 40000; i++) {
        const payload = Array.from({ length: Math.floor(random() * 5) }, () => alphabet[Math.floor(random() * alphabet.length)]!).flat()
        const text = pathText(make(...payload))
        const key = payload.join(",")
        const other = seen.get(text)
        if (other !== undefined && other !== key) collisions++
        seen.set(text, key)
      }
      expect(collisions).toBe(0)
      expect(seen.size).toBeGreaterThan(5000)
    })
  }
})

describe("every native path on screen goes through pathText", () => {
  const SRC = join(__dirname, "..")
  const files = (dir: string): string[] =>
    readdirSync(dir).flatMap((name) => {
      const path = join(dir, name)
      if (statSync(path).isDirectory()) return name === "__fixtures__" || name === "test" || name === "paraglide" ? [] : files(path)
      return /\.(ts|tsx)$/.test(name) && !/\.(test|stories)\./.test(name) ? [path] : []
    })

  // `display` of a frame is no path; a path's own `.display` is read only by `pathText`, or marked where a wire is built.
  const allowed = /\.display(?=\.(?:name|path)\b)|display=\{[\w.]+\.display\}/g

  it("reads a path's `.display` nowhere else", () => {
    const offenders = files(SRC)
      .filter((file) => !file.endsWith("/lib/path-text.ts"))
      .flatMap((file) =>
        readFileSync(file, "utf8")
          .split("\n")
          .flatMap((line, i) => (/\.display\b/.test(line.replace(allowed, "")) && !line.includes("pathtext-ok") ? [`${relative(SRC, file)}:${i + 1}: ${line.trim()}`] : [])),
      )
    expect(offenders).toEqual([])
  })

  // Text that names a path keys, compares, dedupes or splits it nowhere: `pathKey`, `samePath`, `componentsKey` and `pathComponents` do.
  const TEXT = String.raw`\b(?:pathText|nameText)\(`
  const KEYED = [
    String.raw`getRowId[=:]\s*\{?\s*\([^)]*\)\s*=>[^,}]*` + TEXT,
    String.raw`\bkey=\{[^}]*` + TEXT,
    String.raw`\bkey:\s*(?:\x60[^\x60]*)?` + TEXT,
    String.raw`(?:Id|Key|id|key)\s*=\s*\([^)]*\)[^=\n]*=>[^\n]*` + TEXT,
    String.raw`\[\s*` + TEXT + String.raw`[^\]]*,`,
    String.raw`\.(?:has|get|set|add|delete|includes|indexOf)\(\s*` + TEXT,
    String.raw`(?:===|!==)\s*` + TEXT,
    TEXT + String.raw`[^()]*(?:\([^()]*\))?[^()]*\)\s*(?:===|!==|\.split\()`,
    String.raw`hashKey\([^\n]*` + TEXT,
  ].map((source) => new RegExp(source))

  const keyedBy = (line: string) => !line.includes("path-key-ok") && KEYED.some((re) => re.test(line))

  it("keys, compares and splits a path by its native payload, never by its text", () => {
    const offenders = files(SRC).flatMap((file) =>
      readFileSync(file, "utf8")
        .split("\n")
        .flatMap((line, i) => (keyedBy(line) ? [`${relative(SRC, file)}:${i + 1}: ${line.trim()}`] : [])),
    )
    expect(offenders).toEqual([])
  })

  it("catches each way a path's text can become its identity", () => {
    for (const line of [
      "getRowId={(f) => pathText(f.path)}",
      "getRowId: (d) => nameText(d.path),",
      "<p key={pathText(path)}>",
      "{ key: `${r.id}:${pathText(e.path)}`, path }",
      "const entryId = (e: CleanUpEntry) => pathText(e.path)",
      "new Map(xs.map((f) => [pathText(f.path), f]))",
      "ticked.includes(pathText(f.path))",
      "seen.has(nameText(p))",
      "(f) => pathText(f.path) === path",
      "a === pathText(b)",
      "pathText(path).split(/[\\\\/]/)",
      "hashKey([pathText(p)])",
    ])
      expect(keyedBy(line), line).toBe(true)
    for (const line of ["cell: (f) => pathText(f.path), sortValue: (f) => pathText(f.path)", "{ key: pathKey(r.path), path: pathText(r.path) }", "[a.id, nameText(a.relativePath)]"])
      expect(keyedBy(line), line).toBe(false)
  })
})
