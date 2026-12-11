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
  groupName: string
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
  if (!focalLengthMm || !pixelSizeUm || !widthPx || !heightPx) return null
  const bin = binning ?? 1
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

export interface RowInput {
  suggestion: ProjectSuggestion
  detail: SessionDetail_Serialize
  label: string
  rigName: string
  subjectName: string
  groupName: string
  equipment: Equipment | undefined
  target: SkyCoordinates | null | undefined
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
    .map((mem) => ({ quality: mem.applicableQuality, verified: mem.copies.some((id) => byId.get(id)?.availability === "available") }))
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
    startAt: summary.session.dateBasis ?? first(assets, (a) => a.effective.dateObs),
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
    groupName: input.groupName,
    object: first(assets, (a) => (a.effective.object?.trim() ? a.effective.object.trim() : null)),
    gain: meta((a) => a.effective.gain),
    offset: meta((a) => a.effective.offset),
    binning,
    temperatureC: meta((a) => a.effective.setTemperatureC),
    field,
    pointing,
    footprint,
    distanceDeg: pointing && targetAt ? separationDeg(pointing, targetAt) : null,
    blocked: input.blocked,
  }
}

/** Integration of a row's frames; null without an exposure. */
export function integrationS(row: Pick<PickerRow, "exposureS">, frames: number): number | null {
  return row.exposureS === null ? null : row.exposureS * frames
}

/**
 * The default order: footprints first, then pointings only, each nearest the
 * Target first; Position unknown last. shortcut: footprints are ordered by
 * distance alone, since no overlap measure is fixed yet (J21 G2); add the
 * overlap once D01 gives it a value.
 */
export function geometryOrder(rows: readonly PickerRow[]): PickerRow[] {
  const tier = (r: PickerRow) => (r.footprint && r.distanceDeg !== null ? 0 : r.distanceDeg !== null ? 1 : 2)
  return [...rows].sort((a, b) => tier(a) - tier(b) || (a.distanceDeg ?? 0) - (b.distanceDeg ?? 0) || a.label.localeCompare(b.label))
}

/** The OBJECT facet's one value: lights without an OBJECT header. */
export const MISSING_OBJECT = "missing"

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
  group: (r) => r.groupName,
  gain: (r) => (r.gain === null ? null : String(r.gain)),
  offset: (r) => (r.offset === null ? null : String(r.offset)),
  binning: (r) => (r.binning === null ? null : String(r.binning)),
  temperature: (r) => (r.temperatureC === null ? null : String(r.temperatureC)),
}

/** The facets the expanded controls add. */
export const EXPANDED_FACETS = ["gain", "offset", "binning", "temperature", "rig", "group"] as const

/** The rows the filters and the search keep. Filters never change a row, only whether it shows. */
export function filterRows(rows: readonly PickerRow[], filters: PickerFilters, search: string): PickerRow[] {
  const text = search.trim().toLowerCase()
  return rows.filter((r) => {
    for (const [id, value] of Object.entries(filters)) {
      const picked = Array.isArray(value) ? value : value ? [value] : []
      if (picked.length === 0) continue
      const of = FACETS[id]?.(r) ?? null
      const values = of === null ? [] : typeof of === "string" ? [of] : of
      if (!values.some((v) => picked.includes(v))) return false
    }
    if (!text) return true
    return [r.label, r.rigName, r.subjectName, r.groupName, r.object ?? "", r.channel ?? ""].some((s) => s.toLowerCase().includes(text))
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
