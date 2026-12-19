import { describe, expect, it } from "vitest"
import type { GoalSpec, GoalTemplate, QualityCriterion } from "@/api/ipc"
import { specsOf } from "@/components/domain/goal-fields"
import { draftOf } from "./goal-draft"

const usable: QualityCriterion = { criterion: "usable_only" }
const fwhm = (maxArcsec: number): QualityCriterion => ({ criterion: "max_fwhm_median", maxArcsec })
const hours = (channel: string, qualityBars: QualityCriterion[]): GoalSpec => ({ kind: "integration", channel, goalSeconds: 3600, qualityBars })
const template = (goals: GoalSpec[]): GoalTemplate => ({ id: "t", name: "t", builtin: true, revision: 1, goals, deadline: null, balanceBandPercent: 10 })

describe("goal draft quality bars (PRJ-FR-03, D-W90)", () => {
  it.each([
    ["usable first", [usable, fwhm(2)]],
    ["FWHM first", [fwhm(2), usable]],
  ])("keeps both of a goal's bars (%s)", (_name, criteria) => {
    const [goal] = specsOf(draftOf(template([hours("Ha", criteria)])))
    expect(goal?.qualityBars).toEqual([usable, fwhm(2)])
  })

  it("each goal keeps its own bar", () => {
    const draft = draftOf(template([hours("Ha", [fwhm(2)]), hours("OIII", [usable, fwhm(3.5)]), hours("SII", [])]))
    expect(specsOf(draft).map((g) => g.qualityBars)).toEqual([[fwhm(2)], [usable, fwhm(3.5)], undefined])
  })

  it("an edited FWHM value changes only that goal's bar", () => {
    const draft = draftOf(template([hours("Ha", [usable, fwhm(2)]), hours("OIII", [fwhm(2)])]))
    const [ha, oiii] = draft.values
    const edited = { ...draft, values: [{ ...ha!, qualityBar: { kind: "usable-max-fwhm" as const, maxArcsec: 3.5 } }, oiii!] }
    expect(specsOf(edited).map((g) => g.qualityBars)).toEqual([[usable, fwhm(3.5)], [fwhm(2)]])
  })

  it("a cleared FWHM limit keeps the goal's Usable-only bar", () => {
    const draft = draftOf(template([hours("Ha", [usable, fwhm(2)])]))
    const [ha] = draft.values
    expect(specsOf({ ...draft, values: [{ ...ha!, qualityBar: { kind: "usable-only" } }] })[0]?.qualityBars).toEqual([usable])
  })
})
