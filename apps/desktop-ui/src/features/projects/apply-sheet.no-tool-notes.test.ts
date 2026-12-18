/**
 * Owner ruling 2026-12-11: the Apply sheet shows no tool notes. In particular
 * the SASpro "needs two passes" note is gone from the sheet and the catalogues.
 */
import { readFileSync } from "node:fs"
import { describe, expect, it } from "vitest"

const read = (rel: string) => readFileSync(new URL(rel, import.meta.url), "utf8")

describe("Apply sheet tool notes", () => {
  it("has no SASpro note in the sheet source", () => {
    expect(read("./apply-sheet.tsx")).not.toMatch(/saspro|two[ -]pass/i)
  })

  it.each(["en-GB", "pt-BR"])("has no SASpro or two-pass message in %s", locale => {
    const catalogue = JSON.parse(read(`../../../messages/${locale}.json`)) as Record<string, string>
    const hits = Object.entries(catalogue).filter(([, v]) => typeof v === "string" && /saspro|two[ -]pass/i.test(v))
    expect(hits).toEqual([])
  })
})
