// @vitest-environment node
import { describe, expect, it } from "vitest"
import { curveInvalid, firstInvalidIndex, invalidCells, MOON_BANDS, type MoonAvoidance, rebaseEdits } from "./moon-curve"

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

describe("rebaseEdits", () => {
  const theirs = { distanceDeg: 45, widthDays: 3 }
  const mine = { distanceDeg: 30, widthDays: 2 }
  it("keeps another writer's band the user left alone", () => {
    const fresh = { ...all(), OIII: theirs } as Parameters<typeof rebaseEdits>[1]
    const { moon, clashes } = rebaseEdits(all(), fresh, all({ L: mine }), new Set(["L"]))
    expect(moon).toEqual(all({ L: mine, OIII: theirs }))
    expect(clashes).toEqual([])
  })
  it("names an edited band the other writer changed to another curve", () => {
    const fresh = { ...all(), L: theirs } as Parameters<typeof rebaseEdits>[1]
    expect(rebaseEdits(all(), fresh, all({ L: mine }), new Set(["L"])).clashes).toEqual(["L"])
    expect(rebaseEdits(all(), { ...fresh, L: mine }, all({ L: mine }), new Set(["L"])).clashes).toEqual([])
  })
})
