import { describe, expect, it } from "vitest"
import { formatCount, formatHours, numberText } from "@/lib/format"
import { m } from "@/lib/i18n"
import { barOfCriteria, barWithFwhm, criteriaOfBar, kindsLine, qualityBarFor, specOfValue } from "./goal-fields"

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
