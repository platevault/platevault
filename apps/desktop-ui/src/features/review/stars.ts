/**
 * The Stars overlay's geometry and the star cutouts' pixels (PIX-FR-05).
 * Rings are drawn on one canvas over the plate, so a frame with thousands of
 * stars adds one element, not one per star. A ring's size follows Plate's
 * star rings: about 2.2 FWHM, never under the minimum.
 */
import type { StarCutouts_Serialize, StarRecord, Wire } from "@/api/ipc"
import type { ViewWindow } from "@/components/domain/plate"
import { CUTOUT_SIZE, type CutoutKind } from "@/components/domain/star-cutouts"

/** The smallest ring, and the smallest pick distance, in canvas pixels. */
const MIN_RADIUS = 5
const MIN_PICK = 10
/** A sample that is not a number: drawn in this colour, never as data (PIX-FR-09). */
const INVALID = [200, 40, 40] as const

/** A star's ring radius in canvas pixels at `scale` source pixels per canvas pixel. */
export function starRadius(star: StarRecord, scale: number): number {
  return Math.max(MIN_RADIUS, ((star.fwhmPx ?? 6) * 2.2) / scale)
}

/** Where a star draws on the canvas; null for a star with no recorded position. */
export function starPoint(star: StarRecord, window: ViewWindow): { x: number; y: number } | null {
  if (star.x === null || star.y === null) return null
  return { x: (star.x - window.x0) / window.scale, y: (star.y - window.y0) / window.scale }
}

/** Whether a star's centre lies on the canvas: the overlay draws, and so picks, only these. */
function onCanvas(at: { x: number; y: number }, window: ViewWindow): boolean {
  return at.x >= 0 && at.y >= 0 && at.x <= window.width && at.y <= window.height
}

/** The drawn star whose ring holds the canvas point, nearest first; null when none does. */
export function hitStar(stars: readonly StarRecord[], window: ViewWindow, x: number, y: number): StarRecord | null {
  let best: StarRecord | null = null
  let bestDistance = Infinity
  for (const star of stars) {
    const at = starPoint(star, window)
    if (!at || !onCanvas(at, window)) continue
    const distance = Math.hypot(at.x - x, at.y - y)
    if (distance <= Math.max(MIN_PICK, starRadius(star, window.scale)) && distance < bestDistance) {
      best = star
      bestDistance = distance
    }
  }
  return best
}

/** Draws every star inside the window: fitted solid, failed and unfitted dashed, the chosen one thicker. */
export function drawStars(context: CanvasRenderingContext2D, stars: readonly StarRecord[], window: ViewWindow, chosen: number | null, colours: { fitted: string; failed: string; chosen: string }) {
  for (const dashed of [false, true]) {
    context.beginPath()
    context.setLineDash(dashed ? [3, 2] : [])
    context.lineWidth = 1.5
    context.strokeStyle = dashed ? colours.failed : colours.fitted
    for (const star of stars) {
      if ((star.state !== "fitted") !== dashed || star.index === chosen) continue
      const at = starPoint(star, window)
      if (!at || !onCanvas(at, window)) continue
      const r = starRadius(star, window.scale)
      context.moveTo(at.x + r, at.y)
      context.arc(at.x, at.y, r, 0, Math.PI * 2)
    }
    context.stroke()
  }
  const pick = chosen === null ? undefined : stars.find((s) => s.index === chosen)
  const at = pick ? starPoint(pick, window) : null
  if (pick && at) {
    context.beginPath()
    context.setLineDash(pick.state === "fitted" ? [] : [3, 2])
    context.lineWidth = 2.5
    context.strokeStyle = colours.chosen
    context.arc(at.x, at.y, starRadius(pick, window.scale), 0, Math.PI * 2)
    context.stroke()
  }
}

const finite = (value: Wire | undefined): value is number => typeof value === "number" && Number.isFinite(value)

/**
 * One kind of a star's cutout at `CUTOUT_SIZE`, nearest-neighbour from its fit box.
 * Observed and fitted share the observed range; the residual is centred on mid grey.
 * A kind the library did not return draws as an empty, transparent cutout.
 */
export function cutoutImage(cutouts: StarCutouts_Serialize, kind: CutoutKind, size = CUTOUT_SIZE): ImageData {
  const image = new ImageData(size, size)
  const values: readonly Wire[] | null = kind === "observed" ? cutouts.observed : kind === "fitted" ? cutouts.fitted : cutouts.residual
  if (!values || cutouts.width <= 0 || cutouts.height <= 0) return image
  const observed = cutouts.observed.filter(finite)
  const lo = observed.length > 0 ? Math.min(...observed) : 0
  const hi = observed.length > 0 ? Math.max(...observed) : 1
  const residuals = (cutouts.residual ?? []).filter(finite).map(Math.abs)
  const span = Math.max(1e-9, ...residuals)
  for (let j = 0; j < size; j += 1) {
    const sy = Math.min(cutouts.height - 1, Math.floor((j * cutouts.height) / size))
    for (let i = 0; i < size; i += 1) {
      const sx = Math.min(cutouts.width - 1, Math.floor((i * cutouts.width) / size))
      const value = values[sy * cutouts.width + sx]
      const o = (j * size + i) * 4
      image.data[o + 3] = 255
      if (!finite(value)) {
        image.data.set(INVALID, o)
        continue
      }
      const level = kind === "residual" ? 0.5 + value / (2 * span) : (value - lo) / Math.max(1e-9, hi - lo)
      const g = Math.round(Math.min(1, Math.max(0, level)) * 255)
      image.data[o] = g
      image.data[o + 1] = g
      image.data[o + 2] = g
    }
  }
  return image
}
