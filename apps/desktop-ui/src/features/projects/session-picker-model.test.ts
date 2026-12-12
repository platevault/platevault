/**
 * The picker's rows, order, filters and selection (066 VSEL-FR-03 to 06, J21
 * S3-S8), from Library session reads alone.
 */
import { describe, expect, it } from "vitest"
import { asset, REDCAT, row } from "./session-picker-fixture"
import { captureInstant, equipmentField, filterRows, geometryOrder, hiddenSelected, MISSING_OBJECT, overlapShare, selectMatching, separationDeg } from "./session-picker-model"

describe("geometry evidence (VSEL-FR-04)", () => {
  it("computes the field from confirmed equipment with its inputs", () => {
    const f = equipmentField(REDCAT, 6248, 4176, 1)
    if (f?.kind !== "equipment") throw new Error("no equipment field")
    expect(f.pixelScaleArcsec).toBeCloseTo(3.102, 2)
    expect(f.widthDeg).toBeCloseTo(5.38, 1)
  })

  it("gives no field for equipment that is not confirmed, or without binning", () => {
    expect(equipmentField({ ...REDCAT, state: "suggested" }, 6248, 4176, 1)).toBeNull()
    expect(equipmentField(REDCAT, 6248, 4176, null)).toBeNull()
  })

  it("draws a footprint only with a pointing, a sky angle and a field", () => {
    expect(row({ id: "a", equipment: REDCAT }).footprint).not.toBeNull()
    expect(row({ id: "b" }).footprint).toBeNull()
    expect(row({ id: "c", equipment: REDCAT, framing: { raDeg: 314.8, decDeg: 44.6, skyAngleDeg: null } }).footprint).toBeNull()
  })

  it("keeps an unknown position null and never reads OBJECT as one", () => {
    const r = row({ id: "x", framing: null })
    expect(r.pointing).toBeNull()
    expect(r.distanceDeg).toBeNull()
    expect(r.object).toBe("NGC 7000")
  })

  it("sorts footprints first, then pointings, then Position unknown, nearest first", () => {
    const rows = [
      row({ id: "unknown", framing: null }),
      row({ id: "far-pointing", framing: { raDeg: 316, decDeg: 45 } }),
      row({ id: "near-pointing", framing: { raDeg: 314.76, decDeg: 44.5 } }),
      row({ id: "footprint", equipment: REDCAT }),
    ]
    expect(geometryOrder(rows).map((r) => r.sessionId)).toEqual(["footprint", "near-pointing", "far-pointing", "unknown"])
  })

  it("sorts footprints by overlap with the Project framing before distance (D01)", () => {
    const framing = { ra: 315.6, dec: 45.0, widthDeg: 5.384, heightDeg: 3.599, angleDeg: 10 }
    const rows = [
      row({ id: "near-apart", equipment: REDCAT, framings: [framing] }),
      row({ id: "far-on", equipment: REDCAT, framings: [framing], framing: { raDeg: 315.6, decDeg: 45.0, skyAngleDeg: 10, field: null } }),
    ]
    const [first, second] = geometryOrder(rows)
    expect(first!.sessionId).toBe("far-on")
    expect(first!.overlap).toBeCloseTo(1, 2)
    expect(second!.overlap).toBeLessThan(first!.overlap!)
    expect(row({ id: "none", equipment: REDCAT }).overlap).toBeNull()
  })

  it("measures the shared area of two footprints", () => {
    const a = { ra: 0, dec: 0, widthDeg: 2, heightDeg: 2, angleDeg: 0 }
    expect(overlapShare(a, a)).toBeCloseTo(1)
    expect(overlapShare(a, { ...a, ra: 1 })).toBeCloseTo(0.5)
    expect(overlapShare(a, { ...a, ra: 5 })).toBe(0)
    expect(overlapShare({ ...a, ra: 359.9 }, { ...a, ra: 0.1 })).toBeCloseTo(0.9, 2)
  })

  it("keeps a footprint first when the Target has no position", () => {
    const noTarget = (o: Parameters<typeof row>[0]) => ({ ...row(o), distanceDeg: null })
    const rows = [noTarget({ id: "a-pointing" }), noTarget({ id: "b-footprint", equipment: REDCAT })]
    expect(geometryOrder(rows).map((r) => r.sessionId)).toEqual(["b-footprint", "a-pointing"])
  })

  it("measures great-circle separation", () => {
    expect(separationDeg({ ra: 0, dec: 0 }, { ra: 90, dec: 0 })).toBeCloseTo(90)
    expect(separationDeg({ ra: 10, dec: 89 }, { ra: 190, dec: 89 })).toBeCloseTo(2)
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
