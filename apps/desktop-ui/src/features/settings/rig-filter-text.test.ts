// @vitest-environment node
/**
 * The dialog's text rules against the writer's: `writer-text-rules.json` is
 * written by `platevault-model`'s `writer_text_rules` test from the Rust rules
 * themselves, so a drift on either side fails here or there.
 */
import { describe, expect, it } from "vitest"
import { filterKey, normalizeValues } from "./__fixtures__/writer-model"
import rules from "./__fixtures__/writer-text-rules.json"
import { formatName, formatValues, parseName, parseValues, rustTrim } from "./rig-filter-text"

const whitespace = new Set(rules.whitespace)
const keys = rules.keys as [string, string][]

describe("rig filter text rules", () => {
  it("trims exactly the characters Rust's trim strips, for every code point", () => {
    const wrong: number[] = []
    for (let cp = 0; cp <= 0x10ffff; cp++) {
      if (cp >= 0xd800 && cp <= 0xdfff) continue
      const c = String.fromCodePoint(cp)
      if ((rustTrim(`${c}a${c}`) === "a") !== whitespace.has(cp)) wrong.push(cp)
    }
    expect(wrong).toEqual([])
  })

  it("keys every sample as the writer's comparison key does (the test host's model)", () => {
    const wrong = keys.filter(([input, key]) => filterKey(input) !== key)
    expect(wrong).toEqual([])
  })

  it("keeps a repeated value's first spelling, as the writer does", () => {
    expect(normalizeValues(["Hé", "He\u0301", " HÉ ", "", "IR"])).toEqual(["Hé", "IR"])
  })

  it("round-trips any saved name and values through the one-line text", () => {
    const saved = ["Ha\r\n3nm", "a\\nb", "x,y", "\\", "tab\there"]
    for (const name of saved) expect(parseName(formatName(name))).toBe(name)
    expect(parseValues(formatValues(saved)).map(rustTrim)).toEqual(saved)
    for (const text of [formatName(saved[0] as string), formatValues(saved)]) expect(text).not.toMatch(/[\r\n]/)
  })

  it("keeps a typed or pasted backslash before any other character", () => {
    expect(parseName("Ha\\X")).toBe("Ha\\X")
    expect(parseName("Ha\\,b\\")).toBe("Ha\\,b\\")
    expect(parseName("a\\\\X\\nb")).toBe("a\\X\nb")
    expect(parseValues("Ha\\X, O\\III\\, 3nm, \\")).toEqual(["Ha\\X", " O\\III, 3nm", " \\"])
    for (const name of ["Ha\\X", "C:\\t\\n"]) expect(parseName(formatName(name))).toBe(name)
  })
})
