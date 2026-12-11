/**
 * The Add sessions… picker's rows (066 VSEL-FR-03 to 06, J21 S3-S7): one row
 * per Project suggestion, with the evidence it is read from, its filters and
 * the default order. Pure, so the order and the filters are tested without a
 * host.
 *
 * Geometry (VSEL-FR-04): a footprint needs a pointing, a sky angle and a field
 * of view; a pointing alone gives a distance; neither reads Position unknown
 * and sorts last. Unknown is null here, never 0. An OBJECT label never stands
 * in for coordinates.
 */
import type { Asset_Serialize, Availability, Equipment, ProjectSuggestion, SessionDetail_Serialize, SkyCoordinates } from "@/api/ipc"
import { keyParts } from "@/components/domain/session-label"
import type { LiveQuality } from "./sessions-tab-count"

/** A rectangle on the sky: centre, field and the angle its long side makes with north. */
export interface Footprint {
  ra: number
  dec: number
  widthDeg: number
  heightDeg: number
  angleDeg: number
}

/** Where a row's field of view comes from, with the inputs it was computed from. */
export type FieldSource =
  | { kind: "equipment"; widthDeg: number; heightDeg: number; widthPx: number; heightPx: number; focalLengthMm: number; pixelScaleArcsec: number; binning: number }
  | { kind: "header"; widthDeg: number; heightDeg: number }

/** One logical capture of a picker row: its Library quality, and whether a copy is live now. */
export interface PickerCapture {
  /** Every copy's asset id: one logical capture is counted once across sessions. */
  copies: string[]
  quality: LiveQuality
  /** A copy is Available now; otherwise its count is last-observed. */
  verified: boolean
}

export interface PickerRow {
  suggestion: ProjectSuggestion
  sessionId: string
  label: string
  night: string | null
  channel: string | null
  exposureS: number | null
  startAt: string | null
  availability: Availability
  locationIds: string[]
  lastObservedAt: string | null
  captures: PickerCapture[]
  usable: number
  unusable: number
  unreviewed: number
  rigId: string
  rigName: string
  subjectName: string
  object: string | null
  gain: number | null
  offset: number | null
  binning: number | null
  temperatureC: number | null
  field: FieldSource | null
  pointing: { ra: number; dec: number } | null
  footprint: Footprint | null
  /** Angular separation from the Target; null when either position is unknown. */
  distanceDeg: number | null
  /** Share of the footprint inside the Project's framing, 0 to 1; null without both footprints. */
  overlap: number | null
  /** Captures with a live copy, and those with only a last-observed count. */
  verifiedFrames: number
  lastObservedFrames: number
  /** What keeps it from being selected, or null. */
  blocked: string | null
}

/** Great-circle separation in degrees. */
export function separationDeg(a: { ra: number; dec: number }, b: { ra: number; dec: number }): number {
  const rad = Math.PI / 180
  const d1 = a.dec * rad
  const d2 = b.dec * rad
  const dRa = (a.ra - b.ra) * rad
  const h = Math.sin((d2 - d1) / 2) ** 2 + Math.cos(d1) * Math.cos(d2) * Math.sin(dRa / 2) ** 2
  return (2 * Math.asin(Math.min(1, Math.sqrt(h)))) / rad
}

/**
 * The field from confirmed equipment: image size in pixels times the pixel
 * scale (206.265 × pixel µm × binning / focal mm, in arcsec). Null when the
 * rig isn't confirmed or any input is missing.
 */
export function equipmentField(equipment: Equipment | undefined, widthPx: number | null, heightPx: number | null, binning: number | null): FieldSource | null {
  if (!equipment || equipment.state !== "confirmed") return null
  const { focalLengthMm, pixelSizeUm } = equipment
  if (!focalLengthMm || !pixelSizeUm || !widthPx || !heightPx || !binning) return null
  const bin = binning
  const pixelScaleArcsec = (206.265 * pixelSizeUm * bin) / focalLengthMm
  return { kind: "equipment", widthDeg: (widthPx * pixelScaleArcsec) / 3600, heightDeg: (heightPx * pixelScaleArcsec) / 3600, widthPx, heightPx, focalLengthMm, pixelScaleArcsec, binning: bin }
}

const known = (value: number | null | undefined): value is number => typeof value === "number" && Number.isFinite(value)

function first<T>(assets: readonly Asset_Serialize[], pick: (a: Asset_Serialize) => T | null | undefined): T | null {
  for (const a of assets) {
    const v = pick(a)
    if (v !== null && v !== undefined) return v
  }
  return null
}

/** The footprint a Project group's framing evidence gives, or null without pointing, sky angle and field. */
export function framingFootprint(f: { raDeg: number | null; decDeg: number | null; skyAngleDeg?: number | null; field?: { widthDeg: number | null; heightDeg: number | null } | null } | null): Footprint | null {
  if (!f || !known(f.raDeg) || !known(f.decDeg) || !known(f.skyAngleDeg) || !f.field || !known(f.field.widthDeg) || !known(f.field.heightDeg)) return null
  return { ra: f.raDeg, dec: f.decDeg, widthDeg: f.field.widthDeg, heightDeg: f.field.heightDeg, angleDeg: f.skyAngleDeg }
}

/** The core's DATE-OBS grammar: date, `T` or space, hh:mm[:ss[.fraction]], then nothing, Z, or ±hh[:]mm. */
const HEADER_TIME = /^(\d{4})-(\d\d)-(\d\d)[T ](\d\d):(\d\d)(?::(\d\d)(?:\.(\d+))?)?(?:([Zz])|([+-])(\d\d):?(\d\d))?$/

/**
 * A capture instant as the core reads DATE-OBS: an offsetless time is UTC, and a
 * date with no time is no instant. NaN when it doesn't parse, or a field is out
 * of range (hour 24, second 60, 30 Feb, a zone past 23 h).
 */
export function captureInstant(raw: string | null | undefined): number {
  const v = raw?.trim().replace(/^'+|'+$/g, "").trim() ?? ""
  const p = HEADER_TIME.exec(v)
  if (!p) return Number.NaN
  const [y, mo, d, h, mi, s] = [p[1], p[2], p[3], p[4], p[5], p[6] ?? "0"].map(Number) as [number, number, number, number, number, number]
  const ms = p[7] ? Number(p[7].slice(0, 3).padEnd(3, "0")) : 0
  const zone = p[9] ? (p[9] === "-" ? -1 : 1) * (Number(p[10]) * 60 + Number(p[11])) : 0
  const clock = new Date(0)
  clock.setUTCFullYear(y, mo - 1, d)
  clock.setUTCHours(h, mi, s, ms)
  const valid = mo >= 1 && mo <= 12 && h <= 23 && mi <= 59 && s <= 59 && Math.abs(zone) < 24 * 60 && Number(p[11] ?? 0) <= 59 && clock.getUTCDate() === d
  return valid ? clock.getTime() - zone * 60_000 : Number.NaN
}

/** The earliest capture instant that parses, as an ISO string; null when none does. */
function earliestInstant(values: readonly (string | null | undefined)[]): string | null {
  let earliest = Number.POSITIVE_INFINITY
  for (const v of values) {
    const t = captureInstant(v)
    if (t < earliest) earliest = t
  }
  return Number.isFinite(earliest) ? new Date(earliest).toISOString() : null
}

export interface RowInput {
  suggestion: ProjectSuggestion
  detail: SessionDetail_Serialize
  label: string
  rigName: string
  subjectName: string
  equipment: Equipment | undefined
  target: SkyCoordinates | null | undefined
  /** The Project framing footprints a footprint is measured against (its groups'). */
  framings?: readonly Footprint[]
  blocked: string | null
}

/** One row from a suggestion and the reads behind it. */
export function pickerRow(input: RowInput): PickerRow {
  const { detail, suggestion } = input
  const { summary } = detail
  const { night, filter, exposure } = keyParts(summary.session.key)
  const assets = detail.assets.filter((a) => a.availability !== "trashed" && a.availability !== "retired")
  const byId = new Map(assets.map((a) => [a.id, a]))
  const captures: PickerCapture[] = detail.members
    .filter((mem) => mem.copies.some((id) => byId.has(id)))
    .map((mem) => ({ copies: mem.copies, quality: mem.applicableQuality, verified: mem.copies.some((id) => byId.get(id)?.availability === "available") }))
  const meta = (pick: (a: Asset_Serialize) => number | null | undefined) => first(assets, (a) => pick(a))
  const binning = meta((a) => a.effective.binningX)
  const framing = summary.session.framing
  const pointing = framing && known(framing.raDeg) && known(framing.decDeg) ? { ra: framing.raDeg, dec: framing.decDeg } : null
  const headerField = framing?.field && known(framing.field.widthDeg) && known(framing.field.heightDeg) ? ({ kind: "header", widthDeg: framing.field.widthDeg, heightDeg: framing.field.heightDeg } as const) : null
  const field = equipmentField(input.equipment, meta((a) => a.effective.width), meta((a) => a.effective.height), binning) ?? headerField
  const angle = framing?.skyAngleDeg
  const footprint = pointing && field && known(angle) ? { ...pointing, widthDeg: field.widthDeg, heightDeg: field.heightDeg, angleDeg: angle } : null
  const t = input.target
  const targetAt = t && known(t.raDeg) && known(t.decDeg) ? { ra: t.raDeg, dec: t.decDeg } : null
  return {
    suggestion,
    sessionId: suggestion.sessionId,
    label: input.label,
    night,
    channel: filter,
    exposureS: exposure,
    startAt: earliestInstant(assets.map((a) => a.effective.dateObs)),
    availability: summary.availability,
    locationIds: summary.locationIds,
    lastObservedAt: summary.lastObservedAt,
    captures,
    usable: captures.filter((c) => c.quality === "usable").length,
    unusable: captures.filter((c) => c.quality === "unusable").length,
    unreviewed: captures.filter((c) => c.quality !== "usable" && c.quality !== "unusable").length,
    rigId: suggestion.rigId,
    rigName: input.rigName,
    subjectName: input.subjectName,
    object: first(assets, (a) => (a.effective.object?.trim() ? a.effective.object.trim() : null)),
    gain: meta((a) => a.effective.gain),
    offset: meta((a) => a.effective.offset),
    binning,
    temperatureC: meta((a) => a.effective.setTemperatureC),
    field,
    pointing,
    footprint,
    distanceDeg: pointing && targetAt ? separationDeg(pointing, targetAt) : null,
    overlap: footprint && input.framings?.length ? Math.max(...input.framings.map((f) => overlapShare(footprint, f))) : null,
    verifiedFrames: captures.filter((c) => c.verified).length,
    lastObservedFrames: captures.filter((c) => !c.verified).length,
    blocked: input.blocked,
  }
}

/** Integration of a row's frames; null without an exposure. */
export function integrationS(row: Pick<PickerRow, "exposureS">, frames: number): number | null {
  return row.exposureS === null ? null : row.exposureS * frames
}

/** A footprint's corners on a tangent plane at `origin`, in degrees. */
function corners(f: Footprint, origin: { ra: number; dec: number }): [number, number][] {
  const rad = Math.PI / 180
  const dRa = ((((f.ra - origin.ra) % 360) + 540) % 360) - 180
  const cx = dRa * Math.cos(origin.dec * rad)
  const cy = f.dec - origin.dec
  const a = f.angleDeg * rad
  const hw = f.widthDeg / 2
  const hh = f.heightDeg / 2
  const offsets: [number, number][] = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]]
  // As the panel outlines: east = x cos + y sin, north = -x sin + y cos.
  return offsets.map(([x, y]) => [cx + x * Math.cos(a) + y * Math.sin(a), cy - x * Math.sin(a) + y * Math.cos(a)])
}

function area(poly: readonly [number, number][]): number {
  let s = 0
  poly.forEach(([x1, y1], i) => {
    const [x2, y2] = poly[(i + 1) % poly.length]!
    s += x1 * y2 - x2 * y1
  })
  return Math.abs(s) / 2
}

/** Clips `subject` by the convex, counter-clockwise `edges` (Sutherland-Hodgman). */
function clip(subject: [number, number][], edges: readonly [number, number][]): [number, number][] {
  let out = subject
  edges.forEach(([ax, ay], i) => {
    const [bx, bY] = edges[(i + 1) % edges.length]!
    const inside = ([x, y]: [number, number]) => (bx - ax) * (y - ay) - (bY - ay) * (x - ax) >= 0
    const cross = ([x1, y1]: [number, number], [x2, y2]: [number, number]): [number, number] => {
      const den = (x1 - x2) * (ay - bY) - (y1 - y2) * (ax - bx)
      const t = ((x1 - ax) * (ay - bY) - (y1 - ay) * (ax - bx)) / den
      return [x1 + t * (x2 - x1), y1 + t * (y2 - y1)]
    }
    const input = out
    out = []
    input.forEach((p, j) => {
      const prev = input[(j + input.length - 1) % input.length]!
      if (inside(p)) {
        if (!inside(prev)) out.push(cross(prev, p))
        out.push(p)
      } else if (inside(prev)) out.push(cross(prev, p))
    })
  })
  return out
}

/** The share of `a`'s area that `b` covers, 0 to 1 (D01: footprint overlap orders suggestions). */
export function overlapShare(a: Footprint, b: Footprint): number {
  const pa = corners(a, a)
  const whole = area(pa)
  if (whole === 0) return 0
  const inter = clip(pa, corners(b, a))
  return inter.length < 3 ? 0 : Math.min(1, area(inter) / whole)
}

/**
 * The default order: footprints first, then pointings only, then Position
 * unknown. Footprints sort by overlap with the Project's framing, largest
 * first, then by distance; pointings by distance (D01: geometry orders
 * suggestions, never decides them).
 */
export function geometryOrder(rows: readonly PickerRow[]): PickerRow[] {
  const tier = (r: PickerRow) => (r.footprint ? 0 : r.pointing ? 1 : 2)
  const far = (r: PickerRow) => r.distanceDeg ?? Number.POSITIVE_INFINITY
  return [...rows].sort((a, b) => tier(a) - tier(b) || (b.overlap ?? -1) - (a.overlap ?? -1) || far(a) - far(b) || a.label.localeCompare(b.label))
}

/** The OBJECT facet's one value: lights without an OBJECT header. */
export const MISSING_OBJECT = "missing"

/** The range facets: a picked bound keeps the rows at or past it; a row without the value is left out. */
export const RANGES: Record<string, { of: (r: PickerRow) => string | number | null; side: "from" | "to" }> = {
  startFrom: { of: (r) => r.startAt, side: "from" },
  startTo: { of: (r) => r.startAt, side: "to" },
  exposureFrom: { of: (r) => r.exposureS, side: "from" },
  exposureTo: { of: (r) => r.exposureS, side: "to" },
}

function inRange(id: string, r: PickerRow, bound: string): boolean {
  const range = RANGES[id]!
  const v = range.of(r)
  if (v === null) return false
  if (typeof v === "number") return range.side === "from" ? v >= Number(bound) : v <= Number(bound)
  const t = captureInstant(v)
  const b = captureInstant(bound)
  if (!Number.isFinite(t) || !Number.isFinite(b)) return false
  return range.side === "from" ? t >= b : t <= b
}

/** Facet id → the values picked; "" or [] picks all. */
export type PickerFilters = Record<string, string | string[]>

/** Each facet's value of a row, as the facet compares it. */
export const FACETS: Record<string, (r: PickerRow) => string | readonly string[] | null> = {
  night: (r) => r.night,
  channel: (r) => r.channel,
  quality: (r) => [...(r.usable > 0 ? ["usable"] : []), ...(r.unusable > 0 ? ["unusable"] : []), ...(r.unreviewed > 0 ? ["unreviewed"] : [])],
  calibration: (r) => (r.blocked === null ? "settled" : "unsettled"),
  location: (r) => r.locationIds,
  availability: (r) => r.availability,
  object: (r) => (r.object ? "present" : MISSING_OBJECT),
  exposure: (r) => (r.exposureS === null ? null : String(r.exposureS)),
  rig: (r) => r.rigId,
  gain: (r) => (r.gain === null ? null : String(r.gain)),
  offset: (r) => (r.offset === null ? null : String(r.offset)),
  binning: (r) => (r.binning === null ? null : String(r.binning)),
  temperature: (r) => (r.temperatureC === null ? null : String(r.temperatureC)),
}

/** The facets the expanded controls add. */
export const EXPANDED_FACETS = ["gain", "offset", "binning", "temperature", "rig"] as const

/** The rows the filters and the search keep. Filters never change a row, only whether it shows. */
export function filterRows(rows: readonly PickerRow[], filters: PickerFilters, search: string): PickerRow[] {
  const text = search.trim().toLowerCase()
  return rows.filter((r) => {
    for (const [id, value] of Object.entries(filters)) {
      const picked = Array.isArray(value) ? value : value ? [value] : []
      if (picked.length === 0) continue
      if (id in RANGES) {
        if (!inRange(id, r, picked[0]!)) return false
        continue
      }
      const of = FACETS[id]?.(r) ?? null
      const values = of === null ? [] : typeof of === "string" ? [of] : of
      if (!values.some((v) => picked.includes(v))) return false
    }
    if (!text) return true
    return [r.label, r.rigName, r.subjectName, r.object ?? "", r.channel ?? ""].some((s) => s.toLowerCase().includes(text))
  })
}

/** Select matching: the rows shown that can be selected, added to the selection. */
export function selectMatching(selected: readonly string[], shown: readonly PickerRow[]): string[] {
  return [...new Set([...selected, ...shown.filter((r) => r.blocked === null).map((r) => r.sessionId)])]
}

/** The selected ids the filters hide. */
export function hiddenSelected(selected: readonly string[], shown: readonly PickerRow[]): number {
  const ids = new Set(shown.map((r) => r.sessionId))
  return selected.filter((id) => !ids.has(id)).length
}
