import { readFileSync } from "node:fs"
import { join } from "node:path"
import { afterEach, describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import { chordLabel, type Hotkey, HOTKEYS, hotkeyCaps, hotkeyLabel, SCOPE_CHAINS } from "./hotkeys"

function catalogue(locale: string): Record<string, unknown> {
  return JSON.parse(readFileSync(join(process.cwd(), "messages", `${locale}.json`), "utf8")) as Record<string, unknown>
}

/** Two entries clash when one chord of one equals a chord of the other. */
function clashes(entries: readonly Hotkey[]): string[] {
  const seen = new Map<string, string>()
  const found: string[] = []
  for (const entry of entries) {
    for (const chord of entry.keys) {
      const chordKey = chord.join("+")
      const other = seen.get(chordKey)
      if (other !== undefined) found.push(`${chordKey}: ${other} and ${entry.id}`)
      seen.set(chordKey, entry.id)
    }
  }
  return found
}

describe("hotkey registry", () => {
  it("has no duplicate chord inside one scope chain", () => {
    for (const chain of SCOPE_CHAINS) {
      expect(clashes(HOTKEYS.filter((entry) => chain.includes(entry.scope)))).toEqual([])
    }
  })

  it("sees a duplicate chord", () => {
    const twin: Hotkey = { ...HOTKEYS[0], id: "twin" }
    expect(clashes([HOTKEYS[0], twin])).toEqual(["Mod+K: palette and twin"])
  })

  it("has a label in en-GB and pt-BR for every entry", () => {
    for (const locale of ["en-GB", "pt-BR"]) {
      const messages = catalogue(locale)
      expect(HOTKEYS.filter((entry) => !(entry.message in messages)).map((entry) => entry.id), locale).toEqual([])
    }
  })

  it("has a scope chain for every scope an entry uses", () => {
    const chained = new Set(SCOPE_CHAINS.flat())
    expect(HOTKEYS.filter((entry) => !chained.has(entry.scope))).toEqual([])
  })
})

describe("hotkeyLabel", () => {
  afterEach(() => vi.unstubAllGlobals())

  it("prints Ctrl+I and Ctrl+A with a separator on Windows and Linux", () => {
    for (const platform of ["Win32", "Linux x86_64"]) {
      vi.stubGlobal("navigator", { platform })
      expect(hotkeyLabel("review.corners", m)).toBe("Ctrl+I")
      expect(hotkeyLabel("review.select-all", m)).toBe("Ctrl+A")
    }
  })

  it("prints the go-to leader as Ctrl+G, and ⌘G on macOS", () => {
    vi.stubGlobal("navigator", { platform: "Win32" })
    expect(hotkeyLabel("go-to", m)).toBe("Ctrl+G")
    vi.stubGlobal("navigator", { platform: "MacIntel" })
    expect(hotkeyLabel("go-to", m)).toBe("⌘G")
  })

  it("prints one cap per key for the table, with the named keys in the catalogue's words", () => {
    vi.stubGlobal("navigator", { platform: "Linux x86_64" })
    expect(hotkeyCaps("palette", m)).toEqual([["Ctrl", "K"]])
    expect(hotkeyCaps("table.first-last", m)).toEqual([[m.key_home()], [m.key_end()]])
  })

  it("prints a sample chord the way the registry prints one", () => {
    vi.stubGlobal("navigator", { platform: "MacIntel" })
    expect(chordLabel(["Shift", "Mod", "C"], m)).toBe("⇧⌘C")
  })
})
