/**
 * The pure checks behind the Moon limits table: which cells of a band's curve
 * are out of range. The ranges are the library's, as the registry entry
 * (crates/platevault-model/src/registry/moon_avoidance.rs) exports them.
 */
import { type Band, MOON_AVOIDANCE_RANGES, type PlanMoonAvoidance, type PlanMoonCurve } from "@/api/ipc"

/** One band's curve as the table edits it: a cleared cell is `null` until Save checks it. */
export type MoonAvoidanceCurve = { [K in keyof PlanMoonCurve]: PlanMoonCurve[K] | null }
/** Every band's curve as the table edits it. */
export type MoonAvoidance = { [B in keyof PlanMoonAvoidance]: MoonAvoidanceCurve }

/** The bands the library criteria hold a curve for, in `Band` order. */
export const MOON_BANDS = ["L", "R", "G", "B", "Ha", "SII", "OIII"] as const satisfies readonly (keyof MoonAvoidance & Band)[]

/** The registry's limits: distance in degrees, width in days. */
export const DISTANCE = MOON_AVOIDANCE_RANGES.distanceDeg
export const WIDTH = MOON_AVOIDANCE_RANGES.widthDays

export type CurveField = "distanceDeg" | "widthDays"
export const CURVE_FIELDS: readonly CurveField[] = ["distanceDeg", "widthDays"]

const inRange = (value: number | null, range: { min: number; max: number }) => value !== null && Number.isFinite(value) && value >= range.min && value <= range.max

/** Whether each cell of a curve is missing or out of range. */
export function curveInvalid(curve: MoonAvoidanceCurve): Record<CurveField, boolean> {
  return { distanceDeg: !inRange(curve.distanceDeg, DISTANCE), widthDays: !inRange(curve.widthDays, WIDTH) }
}

/** The invalid cells of every band, in reading order: band by band, separation then width. */
export function invalidCells(curves: MoonAvoidance): Array<{ band: Band; field: CurveField }> {
  return MOON_BANDS.flatMap((band) => {
    const bad = curveInvalid(curves[band])
    return CURVE_FIELDS.filter((field) => bad[field]).map((field) => ({ band, field }))
  })
}

/** The position, among all cells in reading order, of the first invalid one; -1 when all are valid. */
export function firstInvalidIndex(curves: MoonAvoidance): number {
  const first = invalidCells(curves)[0]
  return first ? MOON_BANDS.indexOf(first.band) * CURVE_FIELDS.length + CURVE_FIELDS.indexOf(first.field) : -1
}

type Moon = MoonAvoidance | PlanMoonAvoidance

const sameCurve = (a: MoonAvoidanceCurve, b: MoonAvoidanceCurve) => a.distanceDeg === b.distanceDeg && a.widthDays === b.widthDays

/**
 * The curves to save over `fresh`, the criteria read now: the bands the user `edited` from the dialog's `draft`, every
 * other band as `fresh` holds it, so a retry after a conflict keeps another writer's edit of a band the user left alone.
 * `clashes` names each edited band that `fresh` changed since `base`, the curves the dialog opened on, to a curve other
 * than the user's: the user resolves those before anything is saved.
 */
export function rebaseEdits(base: Moon, fresh: PlanMoonAvoidance, draft: MoonAvoidance, edited: ReadonlySet<Band>): { moon: MoonAvoidance; clashes: Band[] } {
  const moon: MoonAvoidance = { ...fresh }
  const clashes: Band[] = []
  for (const band of MOON_BANDS) {
    if (!edited.has(band)) continue
    moon[band] = draft[band]
    if (!sameCurve(fresh[band], base[band]) && !sameCurve(fresh[band], draft[band])) clashes.push(band)
  }
  return { moon, clashes }
}
