import { describe, expect, it } from "vitest"
import type { Asset_Serialize, Association_Serialize, ProjectSessionMember, SessionDetail_Serialize } from "@/api/ipc"
import { heldSessionStatus } from "./held-session-status"

const member = { sessionId: "s1", groupId: "g", placement: "framing", targetId: "t1", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-01-01T00:00:00Z" } as ProjectSessionMember
const asset = (id: string, availability: Asset_Serialize["availability"]) => ({ id, availability, lastObservedAt: "2026-01-02T00:00:00Z" }) as Asset_Serialize
const assoc = (over: Partial<Association_Serialize>) => ({ sessionId: "s1", kind: "target", subjectId: "t1", state: "confirmed", evidence: [], ...over }) as Association_Serialize
const detail = (assets: Asset_Serialize[], associations: Association_Serialize[], availability = "available", lastObservedAt: string | null = "2026-01-02T00:00:00Z") =>
  ({ summary: { availability, lastObservedAt }, assets, associations, members: [], lineage: [] }) as unknown as SessionDetail_Serialize

describe("heldSessionStatus", () => {
  it("reports loading and failure apart from a read result", () => {
    expect(heldSessionStatus({ member, detail: undefined, failed: false }).read).toBe("loading")
    expect(heldSessionStatus({ member, detail: undefined, failed: true }).read).toBe("failed")
  })
  it("counts live, offline and trashed copies and flags no live copy", () => {
    const s = heldSessionStatus({ member, detail: detail([asset("a", "offline"), asset("b", "missing"), asset("c", "trashed"), asset("d", "retired")], [], "offline"), failed: false })
    expect(s.counts).toEqual({ total: 3, live: 0, unavailable: 2, trashed: 1 })
    expect(s.noLiveCopy).toBe(true)
    expect(s.countsAreLastObserved).toBe(true)
    expect(s.lastObservedAt).toBe("2026-01-02T00:00:00Z")
  })
  it("treats counts of an available session as live", () => {
    const s = heldSessionStatus({ member, detail: detail([asset("a", "available")], []), failed: false })
    expect(s.counts.live).toBe(1)
    expect(s.countsAreLastObserved).toBe(false)
  })
  it("surfaces the Target association state, evidence kinds and a changed Target", () => {
    const evidence = [{ kind: "alias", normalized: "m31", agrees: true }, { kind: "header", field: "OBJECT", value: "M31" }] as Association_Serialize["evidence"]
    const s = heldSessionStatus({ member, detail: detail([], [assoc({ kind: "equipment", state: "unresolved" }), assoc({ state: "suggested", subjectId: "t2", evidence })]), failed: false })
    expect(s.target).toMatchObject({ state: "suggested", evidence: ["alias", "header"], changed: false })
  })
  it("does not call an unconfirmed suggestion a changed Target, but a confirmed replacement is", () => {
    const weak = [{ kind: "alias", normalized: "m42", agrees: true }, { kind: "header", field: "OBJECT", value: "M42" }] as Association_Serialize["evidence"]
    const strong = [...weak, { kind: "coordinates", ra_deg: 1, dec_deg: 2, qualified: true }] as Association_Serialize["evidence"]
    const suggested = heldSessionStatus({ member, detail: detail([], [assoc({ state: "suggested", subjectId: "t2", evidence: weak })]), failed: false })
    expect(suggested.target).toMatchObject({ changed: false, confirmed: false })
    const agreed = heldSessionStatus({ member, detail: detail([], [assoc({ state: "suggested", subjectId: "t2", evidence: strong })]), failed: false, targetName: "M42" })
    expect(agreed.target).toMatchObject({ changed: true, confirmed: true, subjectId: "t2", subjectName: "M42" })
    const confirmed = heldSessionStatus({ member, detail: detail([], [assoc({ state: "confirmed", subjectId: "t2" })]), failed: false })
    expect(confirmed.target).toMatchObject({ changed: true })
    expect(heldSessionStatus({ member, detail: detail([], [assoc({ state: "confirmed", subjectId: "t1" })]), failed: false }).target?.changed).toBe(false)
  })
  it("keeps the evidence values, including a disagreeing alias", () => {
    const evidence = [{ kind: "alias", normalized: "m42", agrees: false }] as Association_Serialize["evidence"]
    const s = heldSessionStatus({ member, detail: detail([], [assoc({ state: "suggested", subjectId: "t2", evidence })]), failed: false })
    expect(s.target?.items).toEqual(evidence)
  })
  it("counts a capture once across mirrored copies", () => {
    const d = detail([asset("a", "offline"), asset("b", "offline")], [], "offline")
    d.members = [{ copies: ["a", "b"] }] as unknown as SessionDetail_Serialize["members"]
    const s = heldSessionStatus({ member, detail: d, failed: false })
    expect(s.counts).toEqual({ total: 1, live: 0, unavailable: 1, trashed: 0 })
  })
  it("counts a capture live when any copy is available", () => {
    const d = detail([asset("a", "offline"), asset("b", "available")], [])
    d.members = [{ copies: ["a", "b"] }] as unknown as SessionDetail_Serialize["members"]
    expect(heldSessionStatus({ member, detail: d, failed: false }).counts).toEqual({ total: 1, live: 1, unavailable: 0, trashed: 0 })
  })
  it("passes readiness through", () => {
    expect(heldSessionStatus({ member, detail: undefined, failed: false, readiness: "needs_review" }).readiness).toBe("needs_review")
  })
})
