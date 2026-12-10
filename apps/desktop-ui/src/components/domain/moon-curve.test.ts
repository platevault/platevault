import { describe, expect, it } from "vitest"
import type { MoonAvoidance } from "@/api/ipc"
import { curveInvalid, firstInvalidIndex, invalidCells, MOON_BANDS } from "./moon-curve"

const ok = { distanceDeg: 90, widthDays: 7 }
const all = (patch: Partial<MoonAvoidance> = {}): MoonAvoidance => ({ L: ok, R: ok, G: ok, B: ok, Ha: ok, SII: ok, OIII: ok, ...patch })

describe("curveInvalid", () => {
  it.each([
    [{ distanceDeg: 0, widthDays: 0.5 }, false, false],
    [{ distanceDeg: 180, widthDays: 30 }, false, false],
    [{ distanceDeg: 181, widthDays: 7 }, true, false],
    [{ distanceDeg: -1, widthDays: 7 }, true, false],
    [{ distanceDeg: 90, widthDays: 0.4 }, false, true],
    [{ distanceDeg: 90, widthDays: 31 }, false, true],
    [{ distanceDeg: null, widthDays: null }, true, true],
    [{ distanceDeg: Number.NaN, widthDays: 7 }, true, false],
  ])("%j -> distance %s, width %s", (curve, distanceDeg, widthDays) => {
    expect(curveInvalid(curve)).toEqual({ distanceDeg, widthDays })
  })
})

describe("invalidCells", () => {
  it("lists nothing for valid curves", () => {
    expect(invalidCells(all())).toEqual([])
    expect(firstInvalidIndex(all())).toBe(-1)
  })
  it("lists cells band by band, separation first", () => {
    const curves = all({ SII: { distanceDeg: 200, widthDays: 40 }, R: { distanceDeg: 90, widthDays: 0 } })
    expect(invalidCells(curves)).toEqual([
      { band: "R", field: "widthDays" },
      { band: "SII", field: "distanceDeg" },
      { band: "SII", field: "widthDays" },
    ])
    expect(firstInvalidIndex(curves)).toBe(MOON_BANDS.indexOf("R") * 2 + 1)
  })
})
