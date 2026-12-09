/**
 * Select by threshold… (PIX-FR-15, PIX-FR-08, J22 S7a): the frames whose
 * measured value for one metric is above or below a value. It only selects:
 * a mark on the selection it makes asks first (PIX-FR-14). A frame with no
 * value for the metric is named Not measured and never selected.
 *
 * A cutoff carries a unit. FWHM and HFR are measured in pixels, and a cutoff
 * in arcseconds (PIX-AC-14's 3.5″) is compared through each frame's own
 * pixel scale; a frame whose scale is unknown is named apart and never
 * selected.
 */
import type { MetricId, ReviewFrame_Serialize, Units } from "@/api/ipc"
import { metricOf } from "./columns"

export type ThresholdDirection = "above" | "below"

/** The metrics measured as an angle on the sky, whose cutoff may be in pixels or arcseconds. */
export const ANGULAR_METRICS: readonly MetricId[] = ["fwhm_median", "hfr_median"]

export type AngularUnit = "px" | "arcsec"

export interface ThresholdResult {
  /** The frames the threshold selects, in list order. */
  ids: string[]
  /** The frames with no measured value for the metric. */
  notMeasured: string[]
  /** The frames whose value cannot be put in the cutoff's unit: no usable pixel scale. */
  noScale: string[]
}

const ARCSEC_PER_RADIAN = 206264.80624709636

const positive = (n: number | null | undefined): n is number => typeof n === "number" && Number.isFinite(n) && n > 0

/**
 * Arcseconds per pixel from the frame's focal length and pixel size, as the
 * Project quality bar reads it (`pixel_scale_arcsec`,
 * crates/persistence/library/src/projects.rs): it also needs the frame size,
 * and the pixel size already includes binning.
 */
export function pixelScaleArcsec(frame: ReviewFrame_Serialize): number | null {
  const { focalLengthMm, pixelSizeUm, width, height } = frame.asset.effective ?? {}
  if (!positive(focalLengthMm) || !positive(pixelSizeUm) || !positive(width) || !positive(height)) return null
  return (pixelSizeUm / 1000 / focalLengthMm) * ARCSEC_PER_RADIAN
}

/** The value in `unit`, or null when it cannot be converted. */
function inUnit(value: number, from: Units, unit: Units, frame: ReviewFrame_Serialize): number | null {
  if (from === unit) return value
  const scale = pixelScaleArcsec(frame)
  if (scale === null) return null
  if (from === "px" && unit === "arcsec") return value * scale
  if (from === "arcsec" && unit === "px") return value / scale
  return null
}

/** `unit` is the cutoff's unit; without one the value is compared as measured. */
export function thresholdSelection(frames: readonly ReviewFrame_Serialize[], metric: MetricId, direction: ThresholdDirection, value: number | null, unit: Units | null = null): ThresholdResult {
  const ids: string[] = []
  const notMeasured: string[] = []
  const noScale: string[] = []
  for (const frame of frames) {
    const measured = metricOf(frame, metric)
    if (!measured) {
      notMeasured.push(frame.asset.id)
      continue
    }
    const comparable = unit === null ? measured.value! : inUnit(measured.value!, measured.units, unit, frame)
    if (comparable === null) {
      noScale.push(frame.asset.id)
      continue
    }
    if (value === null) continue
    if (direction === "above" ? comparable > value : comparable < value) ids.push(frame.asset.id)
  }
  return { ids, notMeasured, noScale }
}
