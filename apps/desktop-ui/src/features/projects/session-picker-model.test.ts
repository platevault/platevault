/**
 * The picker's rows, order, filters and selection (066 VSEL-FR-03 to 06, J21
 * S3-S8), from Library session reads alone.
 */
import { describe, expect, it } from "vitest"
import { asset, REDCAT, row } from "./session-picker-fixture"
import { equipmentField, filterRows, geometryOrder, hiddenSelected, MISSING_OBJECT, selectMatching, separationDeg } from "./session-picker-model"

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
})
