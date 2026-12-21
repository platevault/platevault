// @vitest-environment node
import { describe, expect, it } from "vitest"
import type { ProjectCapture_Serialize, ProjectSessionMember, SessionAdmission_Serialize, SessionDetail_Serialize } from "@/api/ipc"
import { heldStatus } from "./held-session-status"

const member = { sessionId: "s1", groupId: "g1", placement: "framing", targetId: "t-old", groupingRevision: 3, calibrationGeneration: 1, addedAt: "2026-09-01T00:00:00Z", site: { state: "unknown" as const } } as ProjectSessionMember
const capture = (key: string, asset: string) => ({ captureKey: key, sessionId: "s1", copies: [{ assetId: asset }], inclusion: { state: "included", basis: "library" }, qualityWhenAdded: "usable" }) as unknown as ProjectCapture_Serialize

function detail(over: { available: string[]; offline: string[]; target?: object }): SessionDetail_Serialize {
  const assets = [...over.available.map((id) => ({ id, availability: "available" })), ...over.offline.map((id) => ({ id, availability: "offline" }))]
  return {
    summary: { availability: over.offline.length ? "offline" : "available", lastObservedAt: "2026-10-01T00:00:00Z" },
    assets,
    members: [],
    associations: [{ kind: "target", state: "confirmed", subjectId: "t-new", evidence: [{ kind: "alias", normalized: "ngc7000", agrees: true }, { kind: "conflict", field: "object", values: ["a", "b"] }], ...over.target }],
    lineage: [],
  } as unknown as SessionDetail_Serialize
}

const admission = (over: { unreviewed?: number; superseded?: boolean; revision?: number } = {}) =>
  ({ intake: { unreviewedFrames: over.unreviewed ?? 0, changedFrames: 0, superseded: over.superseded ?? false, groupingRevision: over.revision ?? 3 }, blockers: over.unreviewed ? [{ blocker: "not_ready", readiness: "needs_review" }] : [] }) as unknown as SessionAdmission_Serialize

describe("heldStatus (J25 S2/S2a, J22 S15a)", () => {
  const captures = [capture("a", "a1"), capture("b", "a2"), capture("c", "a3")]

  it("counts captures without an available copy as last observed, not as verified", () => {
    const s = heldStatus(member, captures, detail({ available: ["a1"], offline: ["a2", "a3"] }), admission())
    expect(s.lastObserved).toBe(2)
    expect(s.availability).toBe("offline")
    expect(s.lastObservedAt).toBe("2026-10-01T00:00:00Z")
  })

  it("names the Target the Library now confirms when it differs from the one joined on", () => {
    expect(heldStatus(member, captures, detail({ available: ["a1", "a2", "a3"], offline: [] }), admission()).newTargetId).toBe("t-new")
    expect(heldStatus(member, captures, detail({ available: ["a1"], offline: [], target: { subjectId: "t-old" } }), admission()).newTargetId).toBeNull()
  })

  it("keeps every evidence item of the Target association, not only aliases", () => {
    const footprint = { kind: "footprint", overlap: 0.9, qualified: true }
    const s = heldStatus(member, captures, detail({ available: ["a1"], offline: [], target: { evidence: [footprint] } }), admission())
    expect(s.evidence).toEqual([footprint])
  })

  it("reports readiness and a regroup", () => {
    const s = heldStatus(member, captures, detail({ available: ["a1"], offline: [] }), admission({ unreviewed: 4, revision: 5 }))
    expect([s.readiness, s.unreviewed, s.regrouped]).toEqual(["needs_review", 4, true])
  })
})
