// @vitest-environment node
import { describe, expect, it } from "vitest"
import type { ProjectCapture_Serialize } from "@/api/ipc"
import { frameCount, type LiveQuality } from "./sessions-tab-count"

type Inclusion = ProjectCapture_Serialize["inclusion"]
const IN: Inclusion = { state: "included", basis: "usable" }
const EXPLICIT: Inclusion = { state: "included", basis: "explicit" }
const UNUSABLE: Inclusion = { state: "excluded", basis: "unusable" }
const USER: Inclusion = { state: "excluded", basis: "user" }
const PENDING: LiveQuality = { verification_pending: { previous: "unusable" } }

const light = (n: number, inclusion: Inclusion): ProjectCapture_Serialize => ({ captureKey: `c${n}`, sessionId: "s", copies: [{ assetId: `a${n}` }] as ProjectCapture_Serialize["copies"], inclusion, qualityWhenAdded: "usable" })

describe("frameCount", () => {
  const cases: { name: string; lights: [Inclusion, LiveQuality][]; loaded: boolean; want: [number, number, number, number, number] }[] = [
    // want: included, total, unusableExcluded, userExcluded, otherExcluded
    { name: "settled Unusable after Apply", lights: [[IN, "usable"], [IN, "unusable"]], loaded: true, want: [1, 2, 1, 0, 0] },
    { name: "restore after Apply", lights: [[IN, "usable"], [IN, "usable"]], loaded: true, want: [2, 2, 0, 0, 0] },
    { name: "restore of a light Unusable when added", lights: [[UNUSABLE, "usable"]], loaded: true, want: [1, 1, 0, 0, 0] },
    { name: "pending recheck of an Unusable mark", lights: [[IN, "usable"], [IN, PENDING]], loaded: true, want: [1, 2, 0, 0, 1] },
    { name: "user exclusion stays the user's", lights: [[IN, "usable"], [USER, "unusable"]], loaded: true, want: [1, 2, 0, 1, 0] },
    { name: "explicit inclusion holds over Unusable", lights: [[EXPLICIT, "unusable"]], loaded: true, want: [1, 1, 0, 0, 0] },
    { name: "no live copy is never in", lights: [[EXPLICIT, null]], loaded: true, want: [0, 1, 0, 0, 1] },
    { name: "unloaded session keeps its stored count", lights: [[IN, "unusable"], [UNUSABLE, "usable"], [USER, "usable"]], loaded: false, want: [1, 3, 1, 1, 0] },
  ]
  it("counts the lights a cancelled scan left pending, not other exclusions", () => {
    const lights: [Inclusion, LiveQuality][] = [[IN, PENDING], [IN, PENDING], [IN, null], [EXPLICIT, PENDING], [USER, PENDING], [IN, "usable"]]
    const captures = lights.map(([inclusion], i) => light(i, inclusion))
    const got = frameCount(captures, (c) => lights[captures.indexOf(c)]![1])
    expect(got.awaitingVerification).toBe(2)
    expect(got.otherExcluded).toBe(3)
  })

  it.each(cases)("$name", ({ lights, loaded, want }) => {
    const captures = lights.map(([inclusion], i) => light(i, inclusion))
    const live = loaded ? (c: ProjectCapture_Serialize) => lights[captures.indexOf(c)]![1] : undefined
    const got = frameCount(captures, live)
    expect([got.included, got.total, got.unusableExcluded, got.userExcluded, got.otherExcluded]).toEqual(want)
    expect(got.included + got.unusableExcluded + got.userExcluded + got.otherExcluded).toBe(got.total)
  })
})
