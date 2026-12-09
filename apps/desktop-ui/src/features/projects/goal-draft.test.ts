import { describe, expect, it } from "vitest"
import type { GoalSpec, GoalTemplate } from "@/api/ipc"
import { draftOf, specsOf } from "./goal-draft"

const usable: GoalSpec = { kind: "quality_bar", criterion: { criterion: "usable_only" } }
const fwhm = (maxArcsec: number): GoalSpec => ({ kind: "quality_bar", criterion: { criterion: "max_fwhm_median", maxArcsec } })
const integration: GoalSpec = { kind: "integration", channel: null, goalSeconds: 3600 }
const template = (goals: GoalSpec[]): GoalTemplate => ({ id: "t", name: "t", builtin: true, revision: 1, goals })
const bars = (specs: GoalSpec[]) => specs.filter((g) => g.kind === "quality_bar")

describe("goal draft quality bars", () => {
  it.each([
    ["usable first", [integration, usable, fwhm(2)]],
    ["FWHM first", [integration, fwhm(2), usable]],
  ])("keeps both bars (%s)", (_name, goals) => {
    const draft = draftOf(template(goals))
    expect(draft.maxArcsec).toBe(2)
    expect(bars(specsOf(draft))).toEqual(expect.arrayContaining([usable, fwhm(2)]))
    expect(bars(specsOf(draft))).toHaveLength(2)
  })

  it("an edited FWHM value replaces only the FWHM bar", () => {
    const draft = draftOf(template([integration, usable, fwhm(2)]))
    expect(bars(specsOf({ ...draft, maxArcsec: 3.5 }))).toEqual([usable, fwhm(3.5)])
  })

  it("a cleared FWHM limit drops only the FWHM bar", () => {
    const draft = draftOf(template([integration, usable, fwhm(2)]))
    expect(bars(specsOf({ ...draft, maxArcsec: null }))).toEqual([usable])
  })
})
