import { describe, expect, it } from "vitest"
import type { MetricValue, ReviewFrame_Serialize } from "@/api/ipc"
import { pixelScaleArcsec, thresholdSelection } from "./threshold"

function frameWith(id: string, fwhm: number | null, state: "measured" | "failed" = "measured"): ReviewFrame_Serialize {
  const values: MetricValue[] =
    fwhm === null ? [] : [{ metric: "fwhm_median", label: "FWHM", value: state === "measured" ? fwhm : null, units: "arcsec", state, reason: null, source: { kind: "built_in", method: "psf", version: 1 } } as MetricValue]
  return { asset: { id }, state: { values } } as unknown as ReviewFrame_Serialize
}

// A focal length of 206.264806 mm makes the pixel scale equal the pixel size in µm, in ″/px.
const UNIT_FOCAL_MM = 206.264806247

function frameAt(id: string, fwhm: number, units: "px" | "arcsec", scale: number | null): ReviewFrame_Serialize {
  const values = [{ metric: "fwhm_median", label: "FWHM", value: fwhm, units, state: "measured", reason: null, source: { kind: "built_in", method: "psf", version: 1 } } as MetricValue]
  const effective = { focalLengthMm: scale === null ? null : UNIT_FOCAL_MM, pixelSizeUm: scale, width: 100, height: 100 }
  return { asset: { id, effective }, state: { values } } as unknown as ReviewFrame_Serialize
}

describe("threshold selection (PIX-FR-15, J22 S7a)", () => {
  const frames = [frameWith("a", 3.2), frameWith("b", 3.6), frameWith("c", null), frameWith("d", 4.1), frameWith("e", 3.5), frameWith("f", 9, "failed")]

  it("selects exactly the measured frames above the value, in list order", () => {
    expect(thresholdSelection(frames, "fwhm_median", "above", 3.5).ids).toEqual(["b", "d"])
  })

  it("selects the measured frames below the value", () => {
    expect(thresholdSelection(frames, "fwhm_median", "below", 3.5).ids).toEqual(["a"])
  })

  it("names the frames with no value as not measured and never selects them", () => {
    const result = thresholdSelection(frames, "fwhm_median", "above", 0)
    expect(result.ids).toEqual(["a", "b", "d", "e"])
    expect(result.notMeasured).toEqual(["c", "f"])
  })

  it("selects nothing without a value", () => {
    expect(thresholdSelection(frames, "fwhm_median", "above", null)).toEqual({ ids: [], notMeasured: ["c", "f"], noScale: [] })
  })
})

describe("threshold in arcseconds through each frame's pixel scale (PIX-AC-14, J22 S7a)", () => {
  // a: 2 px at 2″/px = 4″. b: 3 px at 1″/px = 3″. e: 4 px at 0.5″/px = 2″. c: no scale. d: recorded in ″.
  const frames = [frameAt("a", 2, "px", 2), frameAt("b", 3, "px", 1), frameAt("c", 5, "px", null), frameAt("d", 3.6, "arcsec", null), frameAt("e", 4, "px", 0.5)]

  it("reads the scale from focal length and pixel size, and none when one is missing", () => {
    expect(pixelScaleArcsec(frames[0]!)).toBeCloseTo(2, 6)
    expect(pixelScaleArcsec(frames[2]!)).toBeNull()
  })

  it("compares a cutoff in arcseconds with each frame's FWHM in arcseconds, not its pixels", () => {
    // In pixels, 3.5 would pick e (4 px) and not a (2 px); in arcseconds it is the other way round.
    const result = thresholdSelection(frames, "fwhm_median", "above", 3.5, "arcsec")
    expect(result.ids).toEqual(["a", "d"])
    expect(result.noScale).toEqual(["c"])
    expect(result.notMeasured).toEqual([])
  })

  it("compares a cutoff in pixels with pixels, converting an arcsecond value through its scale", () => {
    const result = thresholdSelection(frames, "fwhm_median", "above", 3.5, "px")
    expect(result.ids).toEqual(["c", "e"])
    expect(result.noScale).toEqual(["d"])
  })
})
