// @vitest-environment node
/**
 * The picker's rows, filters and selection (066 VSEL-FR-03 to 06, J21
 * S3-S8), from the Library's picker read and session reads.
 */
import { describe, expect, it } from "vitest"
import { asset, HEADER_FOV, row } from "./session-picker-fixture"
import { captureInstant, filterRows, hiddenSelected, MISSING_OBJECT, selectMatching } from "./session-picker-model"

describe("geometry evidence (VSEL-FR-04)", () => {
  it("draws a footprint only with a pointing, a sky angle and the read's field", () => {
    expect(row({ id: "a", read: { fov: HEADER_FOV } }).footprint).not.toBeNull()
    expect(row({ id: "b" }).footprint).toBeNull()
    expect(row({ id: "c", read: { fov: HEADER_FOV }, framing: { raDeg: 314.8, decDeg: 44.6, skyAngleDeg: null } }).footprint).toBeNull()
  })

  it("takes separation, overlap, provenance and the joined group from the read", () => {
    const r = row({ id: "a", read: { fov: { ...HEADER_FOV!, provenance: "equipment" }, separationDeg: 0.42, overlapPercent: 87.5, joins: { groupId: null, name: "Esprit · Framing 1", framingUnknown: true }, addsRig: true } })
    expect([r.distanceDeg, r.overlapPercent, r.field?.kind]).toEqual([0.42, 87.5, "equipment"])
    expect(r.joins).toEqual({ groupId: null, name: "Esprit · Framing 1", framingUnknown: true })
    expect(r.addsRig).toBe(true)
  })

  it("keeps an unknown position null, never 0, and never reads OBJECT as one", () => {
    const r = row({ id: "x", framing: null })
    expect(r.pointing).toBeNull()
    expect(r.distanceDeg).toBeNull()
    expect(r.overlapPercent).toBeNull()
    expect(r.object).toBe("NGC 7000")
  })
})

describe("filters and selection (VSEL-FR-05/06)", () => {
  const rows = [row({ id: "ha", filter: "Ha" }), row({ id: "oiii", filter: "OIII" }), row({ id: "blocked", filter: "OIII", blocked: "Choose its flats first" }), row({ id: "no-object", filter: "Ha", assets: [asset("n0", "available", { object: null }), asset("n1", "available", { object: " " })] })]

  it("keeps rows that match every facet", () => {
    expect(filterRows(rows, { channel: ["OIII"] }, "").map((r) => r.sessionId)).toEqual(["oiii", "blocked"])
    expect(filterRows(rows, { object: [MISSING_OBJECT] }, "").map((r) => r.sessionId)).toEqual(["no-object"])
    expect(filterRows(rows, { calibration: ["unsettled"] }, "").map((r) => r.sessionId)).toEqual(["blocked"])
  })

  it("Select matching adds the shown selectable rows and keeps the rest", () => {
    const shown = filterRows(rows, { channel: ["OIII"] }, "")
    expect(selectMatching(["ha"], shown)).toEqual(["ha", "oiii"])
  })

  it("counts the selected rows the filters hide; filters never drop them", () => {
    const shown = filterRows(rows, { channel: ["OIII"] }, "")
    expect(hiddenSelected(["ha", "oiii"], shown)).toBe(1)
  })

  it("keeps the rows inside a date-time or exposure range", () => {
    const timed = [
      row({ id: "early", dateBasis: "date-loc-noon", assets: [asset("e", "available", { dateObs: "2026-09-10T21:00:00Z" })], qualities: ["usable"], exposureS: 60 }),
      row({ id: "mid", dateBasis: "date-loc-noon", assets: [asset("m", "available", { dateObs: "2026-09-18T22:00:00Z" }), asset("m2", "available", { dateObs: "2026-09-18T21:00:00Z" })], qualities: ["usable", "usable"], exposureS: 180 }),
      row({ id: "late", dateBasis: "date-loc-noon", assets: [asset("l", "available", { dateObs: "2026-09-25T21:00:00Z" })], qualities: ["usable"], exposureS: 300 }),
    ]
    expect(timed[1]!.startAt).toBe("2026-09-18T21:00:00.000Z")
    expect(captureInstant("2026-09-18T21:00:00")).toBe(Date.parse("2026-09-18T21:00:00Z"))
    expect(captureInstant("2026-09-18T23:00:00+02:00")).toBe(Date.parse("2026-09-18T21:00:00Z"))
    expect(captureInstant("2026-09-18")).toBeNaN()
    expect(captureInstant(" '2026-09-18 21:00:00' ")).toBe(Date.parse("2026-09-18T21:00:00Z"))
    expect(captureInstant("2026-09-18T21:00:00.250-0130")).toBe(Date.parse("2026-09-18T22:30:00.250Z"))
    expect(captureInstant("2026-09-18T23:59:59.99999999999999999Z")).toBe(Date.parse("2026-09-18T23:59:59.999Z"))
    for (const bad of ["2026-09-18 24:00:00", "2026-09-18T21:00:60", "2026-02-30T21:00:00", "2026-09-18T21:00:00+24:00", "2026-09-18T21:00:00 junk"]) expect(captureInstant(bad)).toBeNaN()
    const spaced = row({ id: "spaced", assets: [asset("s", "available", { dateObs: "2026-09-18 21:00:00Z" })], qualities: ["usable"] })
    expect(filterRows([spaced], { startFrom: "2026-09-18T20:00:00.000Z" }, "").map((r) => r.sessionId)).toEqual(["spaced"])
    const ids = (f: Record<string, string>) => filterRows(timed, f, "").map((r) => r.sessionId)
    expect(ids({ startFrom: "2026-09-18T21:00:00Z" })).toEqual(["mid", "late"])
    expect(ids({ startFrom: "2026-09-11T00:00:00Z", startTo: "2026-09-20T00:00:00Z" })).toEqual(["mid"])
    expect(ids({ exposureFrom: "120", exposureTo: "300" })).toEqual(["mid", "late"])
  })

  it("splits a row's frames into verified and last-observed", () => {
    const r = row({ id: "mixed", qualities: ["usable", "usable", "usable"], assets: [asset("m0", "available"), asset("m1", "offline"), asset("m2", "offline")] })
    expect([r.verifiedFrames, r.lastObservedFrames]).toEqual([1, 2])
  })
})
