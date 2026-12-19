import { describe, expect, it } from "vitest"
import { folderName } from "@/features/library/words"
import { componentsKey, nativeWire, pathComponents, pathKey, pathName, samePath, textWire } from "./native-path"
import { nameText, pathText } from "./path-text"

const bytes = (text: string) => [...new TextEncoder().encode(text)]
const units = (text: string) => Array.from({ length: text.length }, (_, i) => text.charCodeAt(i))

describe("native path components", () => {
  it("splits Unix on `/` only and Windows on `/` and `\\`, dropping empty and `.` parts", () => {
    expect(pathComponents(textWire("unix-bytes", "/a//b/./c\\d")).map(pathText)).toEqual(["a", "b", "c\\\\d"])
    expect(pathComponents(textWire("windows-utf16", "C:\\a/b\\\\.\\c")).map(pathText)).toEqual(["C:", "a", "b", "c"])
  })

  it("keeps a byte FE name and a literal `\\xFE` name apart", () => {
    const fe = nativeWire("unix-bytes", [...bytes("/p/"), 0xfe])
    const literal = textWire("unix-bytes", "/p/\\xFE")
    expect(pathKey(fe)).not.toBe(pathKey(literal))
    expect(componentsKey(fe)).not.toBe(componentsKey(literal))
    expect(samePath(pathName(fe)!, pathName(literal)!)).toBe(false)
    expect([nameText(fe), nameText(literal)]).toEqual(["\\xFE", "\\\\xFE"])
    expect([folderName(fe), folderName(literal)]).toEqual(["\\xFE", "\\\\xFE"])
  })

  it("keeps a lone surrogate name and a literal `\\u{D800}` name apart on Windows", () => {
    const lone = nativeWire("windows-utf16", [...units("C:\\"), 0xd800])
    const literal = textWire("windows-utf16", "C:\\\\u{D800}")
    expect(nameText(lone)).not.toBe(nameText(literal))
    expect(componentsKey(lone)).not.toBe(componentsKey(literal))
  })

  it("decodes `display` as the library does", () => {
    expect(nativeWire("unix-bytes", [0x2f, 0xfe]).display).toBe("/\uFFFD")
    expect(nativeWire("unix-bytes", [0xef, 0xbb, 0xbf, 0x61]).display).toBe("\uFEFFa")
    expect(nativeWire("windows-utf16", [0x61, 0xd800]).display).toBe("a\uFFFD")
  })

  for (const [encoding, alphabet, separators] of [
    ["unix-bytes", [0x2f, 0x5c, 0x78, 0x46, 0x45, 0x2e, 0xfe, 0xff, 0xef, 0xbb, 0xbf, 0x61], [0x2f]],
    ["windows-utf16", [0x2f, 0x5c, 0x75, 0x7b, 0x44, 0x2e, 0xd800, 0xdc00, 0xfeff, 0x61], [0x2f, 0x5c]],
  ] as const) {
    it(`${encoding}: components keep every unit and keys are equal exactly when the components are (seeded property)`, () => {
      let seed = 2396
      const random = () => ((seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) / 4294967296)
      const seen = new Map<string, string>()
      for (let i = 0; i < 20000; i++) {
        const payload = Array.from({ length: Math.floor(random() * 7) }, () => alphabet[Math.floor(random() * alphabet.length)]!)
        const parts = pathComponents(nativeWire(encoding, payload))
        // Rejoined, the components are the payload without empty and `.` parts.
        const kept = parts.flatMap((p) => p.payload)
        expect(kept).toEqual(payload.filter((u, j) => !(separators as readonly number[]).includes(u) && !(u === 0x2e && isDotPart(payload, j, separators))))
        const key = componentsKey(nativeWire(encoding, payload))
        const shape = parts.map((p) => p.payload.join(",")).join("/")
        const other = seen.get(key)
        if (other !== undefined) expect(other).toBe(shape)
        seen.set(key, shape)
        // Component text is injective too, so a name read off a component never merges two names.
        expect(new Set(parts.map((p) => pathText(p))).size).toBe(new Set(parts.map((p) => p.payload.join(","))).size)
      }
    })
  }
})

/** Whether the `.` at `j` is a whole component. */
function isDotPart(payload: readonly number[], j: number, separators: readonly number[]): boolean {
  const before = j === 0 || separators.includes(payload[j - 1]!)
  const after = j === payload.length - 1 || separators.includes(payload[j + 1]!)
  return before && after
}
