import { describe, expect, it } from "vitest"
import { formatCount, formatHours, numberText } from "@/lib/format"
import { m } from "@/lib/i18n"
import { barOfCriteria, barWithFwhm, criteriaOfBar, kindsLine, nextRowIds, qualityBarFor, specOfValue } from "./goal-fields"
import type { RowChange } from "./goal-fields"

describe("kindsLine", () => {
  it("words time with a FWHM limit", () => {
    expect(kindsLine(m, { integrationS: 10 * 3600, frameCount: null, qualityBar: qualityBarFor(2.5) })).toBe(`${formatHours(10 * 3600)} · ${m.domain_quality_max_fwhm({ arcsec: numberText(2.5) })}`)
  })

  it("words a frame count, leaving Usable unsaid", () => {
    expect(kindsLine(m, { integrationS: null, frameCount: 120, qualityBar: qualityBarFor(null) })).toBe(m.project_frames_count({ count: 120, n: formatCount(120) }))
  })

  it("reads Not set without an amount or a limit", () => {
    expect(kindsLine(m, { integrationS: null, frameCount: null, qualityBar: qualityBarFor(null) })).toBe(m.status_not_set())
  })
})

describe("a goal's own quality bar (PRJ-FR-03, D-W90)", () => {
  it.each([
    [[], null],
    [[{ criterion: "usable_only" }], { kind: "usable-only" }],
    [[{ criterion: "max_fwhm_median", maxArcsec: 2.5 }], { kind: "max-fwhm", maxArcsec: 2.5 }],
    [[{ criterion: "usable_only" }, { criterion: "max_fwhm_median", maxArcsec: 2.5 }], { kind: "usable-max-fwhm", maxArcsec: 2.5 }],
  ] as const)("reads %j and writes it back", (criteria, bar) => {
    expect(barOfCriteria(criteria)).toEqual(bar)
    expect(criteriaOfBar(bar)).toEqual(criteria)
  })

  it("a goal without a bar sends no qualityBars, one with a bar sends its own", () => {
    expect(specOfValue({ channel: "Ha", integrationS: 3600, frameCount: null, qualityBar: null })).toEqual({ kind: "integration", channel: "Ha", goalSeconds: 3600 })
    expect(specOfValue({ channel: "OIII", integrationS: null, frameCount: 50, qualityBar: qualityBarFor(3) })).toEqual({
      kind: "frame_count",
      channel: "OIII",
      goalFrames: 50,
      qualityBars: [{ criterion: "usable_only" }, { criterion: "max_fwhm_median", maxArcsec: 3 }],
    })
  })

  it("a FWHM edit keeps whether the bar counts Usable frames only", () => {
    expect(barWithFwhm(null, 2)).toEqual({ kind: "max-fwhm", maxArcsec: 2 })
    expect(barWithFwhm({ kind: "usable-only" }, 2)).toEqual({ kind: "usable-max-fwhm", maxArcsec: 2 })
    expect(barWithFwhm({ kind: "usable-max-fwhm", maxArcsec: 2 }, null)).toEqual({ kind: "usable-only" })
    expect(barWithFwhm({ kind: "max-fwhm", maxArcsec: 2 }, null)).toBeNull()
  })
})

describe("nextRowIds", () => {
  const mint = () => {
    let n = 0
    return () => `new${++n}`
  }
  it.each<[string, string[], RowChange, string[]]>([
    ["an add appends a new id", ["a", "b"], { kind: "add" }, ["a", "b", "new1"]],
    ["a remove drops that row's id", ["a", "b", "c"], { kind: "remove", index: 0 }, ["b", "c"]],
    ["a remove of the last row", ["a", "b"], { kind: "remove", index: 1 }, ["a"]],
    ["a fit to the same length keeps every id", ["a", "b"], { kind: "fit", length: 2 }, ["a", "b"]],
    ["a fit to more rows keeps ids by position and mints the rest", ["a"], { kind: "fit", length: 3 }, ["a", "new1", "new2"]],
    ["a fit to fewer rows drops the tail", ["a", "b", "c"], { kind: "fit", length: 1 }, ["a"]],
    ["a fit of no rows from none", [], { kind: "fit", length: 0 }, []],
  ])("%s", (_, ids, change, expected) => {
    expect(nextRowIds(ids, change, mint())).toEqual(expected)
  })
})
