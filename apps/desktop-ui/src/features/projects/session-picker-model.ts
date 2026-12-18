/**
 * The Add sessions… picker's rows (066 VSEL-FR-03 to 06, J21 S3-S7): one row
 * per Project suggestion, with the evidence it is read from, its filters and
 * the default order. Pure, so the order and the filters are tested without a
 * host.
 *
 * Geometry (VSEL-FR-04): the Library read (`project_session_picker`) gives each
 * row its separation, overlap, field of view with provenance and the group an
 * add would join, in its order. A footprint for the sky view needs a pointing,
 * a sky angle and that field; a pointing alone draws a dot; neither reads
 * Position unknown. Unknown is null here, never 0. An OBJECT label never
 * stands in for coordinates.
 */
import type { Asset_Serialize, Availability, FovProvenance, PickerGroup, PickerRow as ReadRow, SessionDetail_Serialize } from "@/api/ipc"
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

/** A row's field of view and where it comes from. */
export interface FieldSource {
  kind: FovProvenance
  widthDeg: number
  heightDeg: number
}

/** One logical capture of a picker row: its Library quality, and whether a copy is live now. */
export interface PickerCapture {
  /** Every copy's asset id: one logical capture is counted once across sessions. */
  copies: string[]
  quality: LiveQuality
  /** A copy is Available now; otherwise its count is last-observed. */
  verified: boolean
}

export interface PickerRow {
  /** The Library read's row: the basis an add is made at, and what it adds. */
  read: ReadRow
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
  targetName: string
  object: string | null
  gain: number | null
  offset: number | null
  binning: number | null
  temperatureC: number | null
  field: FieldSource | null
  pointing: { ra: number; dec: number } | null
  footprint: Footprint | null
  /** Angular separation from the nearest subject; null when either position is unknown. */
  distanceDeg: number | null
  /** Percent of the footprint shared with the group the add joins; null without both footprints. */
  overlapPercent: number | null
  /** The group an add would put the session in. */
  joins: PickerGroup
  /** The add puts this rig, or this Target, on the Project. */
  addsRig: boolean
  addsTarget: boolean
  /** Captures with a live copy, and those with only a last-observed count. */
  verifiedFrames: number
  lastObservedFrames: number
  /** What keeps it from being selected, or null. */
  blocked: string | null
}

const known = (value: number | null | undefined): value is number => typeof value === "number" && Number.isFinite(value)

function first<T>(assets: readonly Asset_Serialize[], pick: (a: Asset_Serialize) => T | null | undefined): T | null {
  for (const a of assets) {
    const v = pick(a)
    if (v !== null && v !== undefined) return v
  }
  return null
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
  read: ReadRow
  detail: SessionDetail_Serialize
  label: string
  blocked: string | null
}

/** One row from the Library's picker read and the session read behind it. */
export function pickerRow(input: RowInput): PickerRow {
  const { detail, read } = input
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
  const readField = read.fov?.field
  const field: FieldSource | null = read.fov && known(readField?.widthDeg) && known(readField?.heightDeg) ? { kind: read.fov.provenance, widthDeg: readField.widthDeg, heightDeg: readField.heightDeg } : null
  const angle = framing?.skyAngleDeg
  const footprint = pointing && field && known(angle) ? { ...pointing, widthDeg: field.widthDeg, heightDeg: field.heightDeg, angleDeg: angle } : null
  return {
    read,
    sessionId: read.sessionId,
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
    rigId: read.rigId,
    rigName: read.rigName,
    targetName: read.targetDesignation,
    object: first(assets, (a) => (a.effective.object?.trim() ? a.effective.object.trim() : null)),
    gain: meta((a) => a.effective.gain),
    offset: meta((a) => a.effective.offset),
    binning,
    temperatureC: meta((a) => a.effective.setTemperatureC),
    field,
    pointing,
    footprint,
    distanceDeg: read.separationDeg,
    overlapPercent: read.overlapPercent,
    joins: read.joins,
    addsRig: read.addsRig,
    addsTarget: read.addsTarget,
    verifiedFrames: captures.filter((c) => c.verified).length,
    lastObservedFrames: captures.filter((c) => !c.verified).length,
    blocked: input.blocked,
  }
}

/** Integration of a row's frames; null without an exposure. */
export function integrationS(row: Pick<PickerRow, "exposureS">, frames: number): number | null {
  return row.exposureS === null ? null : row.exposureS * frames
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
    return [r.label, r.rigName, r.targetName, r.object ?? "", r.channel ?? ""].some((s) => s.toLowerCase().includes(text))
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

/** One read as the query cache holds it: its last data, its last error and whether a fetch is in flight. */
export interface ReadSnapshot<T> {
  data: T | undefined
  error: unknown
  fetchStatus: "fetching" | "paused" | "idle"
}

/** Where a read stands: settled with data, in flight (a first read, a refetch or a retry), or failed. */
export type ReadStatus = "ready" | "pending" | "error"

function readStatus(read: ReadSnapshot<unknown>): ReadStatus {
  if (read.fetchStatus !== "idle") return "pending"
  if (read.error) return "error"
  return read.data === undefined ? "pending" : "ready"
}

/**
 * The picker's reads as one value: the list read and every session read. Ready only when all of them have
 * settled with nothing in flight and nothing failed; a failure wins over a read in flight. `rows` are the
 * settled rows, in the list read's order: a row whose session read is in flight or failed is not among them,
 * and none are while the list read itself is in flight or failed.
 */
export interface PickerReads {
  status: ReadStatus
  /** The first failure, for the error state's message. */
  error: unknown
  rows: PickerRow[]
}

export function pickerReads<D>(list: ReadSnapshot<{ rows: readonly ReadRow[] }>, details: readonly ReadSnapshot<D>[], row: (read: ReadRow, detail: D) => PickerRow): PickerReads {
  const listStatus = readStatus(list)
  const reads = list.data?.rows ?? []
  const statuses = reads.map((_, i) => (details[i] ? readStatus(details[i]) : "pending"))
  const failed = listStatus === "error" ? list : details.find((_, i) => i < reads.length && statuses[i] === "error")
  const status: ReadStatus = failed ? "error" : listStatus === "pending" || statuses.includes("pending") ? "pending" : "ready"
  const rows = listStatus === "ready" ? reads.flatMap((read, i) => (statuses[i] === "ready" ? [row(read, details[i]!.data as D)] : [])) : []
  return { status, error: failed?.error ?? null, rows }
}

/** Why a picker action cannot run: a read failed, a read is in flight, nothing is selected, or a selected session is not among the settled addable rows. */
export type PickerHold = "failed" | "loading" | "none" | "superseded"

export interface PickerActions {
  /** The settled rows the filters keep: the chips' match count. */
  matching: PickerRow[]
  /** The rows the table and the sky view show: `matching` once the reads are ready, none before. */
  shown: PickerRow[]
  /** What Add sends: the selected settled rows that can be added, in the read's order. The count Add names. */
  submit: PickerRow[]
  /** Selected sessions the filters hide, while the rows show. */
  outside: number
  selectMatching: "failed" | "loading" | null
  add: PickerHold | null
}

/**
 * Select matching, Add and its count, from the reads alone. Add waits for every selected session to settle
 * rather than leaving an unsettled one out: Apply never silently omits an input (VSEL-FR-09). Selected
 * sessions a filter hides stay selected and are sent (VSEL-FR-06).
 */
export function pickerActions(reads: PickerReads, selected: readonly string[], filters: PickerFilters, search: string): PickerActions {
  const hold = reads.status === "error" ? "failed" : reads.status === "pending" ? "loading" : null
  const matching = filterRows(reads.rows, filters, search)
  const shown = hold === null ? matching : []
  const picked = new Set(selected)
  const submit = reads.rows.filter((r) => picked.has(r.sessionId) && r.blocked === null)
  const add = hold ?? (selected.length === 0 ? "none" : submit.length !== picked.size ? "superseded" : null)
  return { matching, shown, submit, outside: hold === null ? hiddenSelected(selected, matching) : 0, selectMatching: hold, add }
}
