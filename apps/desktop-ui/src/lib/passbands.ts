/**
 * A filter's passbands as the dialogs edit them (spec 047 FR-010a to FR-010d):
 * each row is a standard line or a named broadband window at a standard
 * width, or Custom (centre and width, or min and max). The library's
 * normaliser is the authority on validity; the checks here repeat its ranges
 * (`PASSBAND_LIMITS`) so a field names its problem before Save.
 *
 * No class label (narrowband, broadband, multiband) exists here or anywhere
 * in the UI: a filter shows the summary of its passbands.
 */
import { type BuiltInFilter, NAMED_PASSBANDS, PASSBAND_LIMITS, type Passband, STANDARD_FILTERS, STANDARD_LINES, STANDARD_WIDTHS_NM } from "@/api/ipc"
import { formatMaxDecimals } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

/** The `line` or `width` of a row whose value is typed. */
export const CUSTOM = "custom"

/** The named windows L, R, G and B, which have a fixed width. */
export const BROADBAND = NAMED_PASSBANDS.filter((named) => named.broadband)

export interface PassbandRow {
  /** A `STANDARD_LINES` id, a `BROADBAND` id or `CUSTOM`. */
  line: string
  /** A standard width in nm as text, or `CUSTOM`; unused for a broadband window. */
  width: string
  centre: number | null
  fwhm: number | null
  min: number | null
  max: number | null
}

/** The rows of one filter as edited, with the entry mode of Custom rows and the standard filter they started from. */
export interface PassbandsDraft {
  /** A `STANDARD_FILTERS` id, or `CUSTOM`. */
  standard: string
  edges: boolean
  rows: PassbandRow[]
}

export type RowField = "centre" | "fwhm" | "min" | "max"

export interface ResolvedRow {
  passband: Passband | null
  /** Messages for this row, each with the inputs it marks invalid. */
  errors: { message: string; fields: RowField[] }[]
  /** The centre is outside the range the Moon and sky tables are tuned for. */
  estimate: boolean
}

export interface ResolvedPassbands {
  rows: ResolvedRow[]
  /** The passbands to save when every row is valid. */
  passbands: Passband[]
  /** Pairs of row indexes whose passbands overlap. */
  overlaps: [number, number][]
  /** Everything that blocks Save, each naming its row. */
  errors: string[]
}

const NEAR = 1e-6
const near = (a: number, b: number) => Math.abs(a - b) < NEAR
const round3 = (value: number) => Math.round(value * 1000) / 1000

export const standardLine = (id: string) => STANDARD_LINES.find((line) => line.id === id)
const broadband = (id: string) => BROADBAND.find((named) => named.id === id)
export const isBroadband = (row: PassbandRow) => broadband(row.line) !== undefined
/** A row whose inputs are typed: a Custom line or a Custom width. */
export const isCustom = (row: PassbandRow) => !isBroadband(row) && (row.line === CUSTOM || row.width === CUSTOM)

/** The row for one stored passband: a standard line or window where it matches one, else Custom. */
export function rowOf(passband: Passband): PassbandRow {
  const { centreNm, fwhmNm } = passband
  const window = BROADBAND.find((named) => near(named.passband.centreNm, centreNm) && near(named.passband.fwhmNm, fwhmNm))
  const line = STANDARD_LINES.find((candidate) => near(candidate.centreNm, centreNm))
  const width = STANDARD_WIDTHS_NM.find((candidate) => near(candidate, fwhmNm))
  return {
    line: window?.id ?? line?.id ?? CUSTOM,
    width: window ? "" : width === undefined ? CUSTOM : String(width),
    centre: centreNm,
    fwhm: fwhmNm,
    min: round3(centreNm - fwhmNm / 2),
    max: round3(centreNm + fwhmNm / 2),
  }
}

/** The first standard filter with exactly these passbands, in order. */
function standardOf(passbands: readonly Passband[]): string {
  const found = STANDARD_FILTERS.find((filter) => filter.passbands.length === passbands.length && filter.passbands.every((p, i) => near(p.centreNm, passbands[i]?.centreNm ?? NaN) && near(p.fwhmNm, passbands[i]?.fwhmNm ?? NaN)))
  return found?.id ?? CUSTOM
}

export const draftOf = (passbands: readonly Passband[]): PassbandsDraft => ({ standard: standardOf(passbands), edges: false, rows: passbands.map(rowOf) })

/** The draft a standard filter fills in; Custom keeps `current`. */
export function pickStandard(id: string, current: PassbandsDraft): PassbandsDraft {
  const filter = STANDARD_FILTERS.find((candidate) => candidate.id === id)
  return filter ? { standard: id, edges: false, rows: filter.passbands.map(rowOf) } : { ...current, standard: CUSTOM }
}

/** A new row: the Ha line at 7 nm, valid as it stands. */
export const newRow = (): PassbandRow => rowOf({ centreNm: 656.3, fwhmNm: 7 })

/** The row after its line changed: a Custom line keeps the centre it had. */
export function withLine(row: PassbandRow, line: string): PassbandRow {
  const was = valueOf(row)
  const next: PassbandRow = { ...row, line }
  if (broadband(line)) return { ...next, width: "" }
  if (isBroadband(row)) next.width = "7"
  const standard = standardLine(line)
  if (standard) next.centre = standard.centreNm
  else if (was) next.centre = was.centreNm
  return syncEdges(next)
}

/** The row after its width changed: a Custom width keeps the width it had. */
export function withWidth(row: PassbandRow, width: string): PassbandRow {
  const was = valueOf(row)
  const next: PassbandRow = { ...row, width }
  if (width === CUSTOM && was) next.fwhm = was.fwhmNm
  return syncEdges(next)
}

/** Min and max from the centre and width the row holds. */
function syncEdges(row: PassbandRow): PassbandRow {
  const one = valueOf(row)
  return one ? { ...row, min: round3(one.centreNm - one.fwhmNm / 2), max: round3(one.centreNm + one.fwhmNm / 2) } : row
}

/** The rows after the entry mode changed: Custom rows carry their value across. */
export function withEdges(rows: readonly PassbandRow[], edges: boolean): PassbandRow[] {
  return rows.map((row) => {
    if (!isCustom(row)) return row
    if (!edges) {
      const centre = row.min !== null && row.max !== null && row.min < row.max ? { centre: round3((row.min + row.max) / 2), fwhm: round3(row.max - row.min) } : {}
      return { ...row, ...centre }
    }
    return syncEdges(row)
  })
}

/** The centre and width a row holds, and why its edges give none; null where a value is missing. */
function measure(row: PassbandRow, edges: boolean): { centre: number | null; fwhm: number | null; edges: "missing" | "order" | null } {
  if (edges && isCustom(row)) {
    if (row.min === null || row.max === null) return { centre: null, fwhm: null, edges: "missing" }
    if (row.min >= row.max) return { centre: null, fwhm: null, edges: "order" }
    return { centre: (row.min + row.max) / 2, fwhm: row.max - row.min, edges: null }
  }
  return { centre: standardLine(row.line)?.centreNm ?? row.centre, fwhm: row.width === CUSTOM ? row.fwhm : Number(row.width), edges: null }
}

/** The passband a row holds, or null while it holds none. */
const valueOf = (row: PassbandRow): Passband | null => {
  const { centre, fwhm } = measure(row, false)
  return broadband(row.line)?.passband ?? (centre !== null && fwhm !== null ? { centreNm: centre, fwhmNm: fwhm } : null)
}

/** One row as a passband, or the messages naming what is wrong with it. */
export function resolveRow(m: Messages, row: PassbandRow, edges: boolean): ResolvedRow {
  const window = broadband(row.line)
  if (window) return { passband: window.passband, errors: [], estimate: false }
  const errors: ResolvedRow["errors"] = []
  const typed = edges && isCustom(row)
  const { centre, fwhm, edges: edge } = measure(row, edges)
  if (edge === "missing") errors.push({ message: m.common_enter_number(), fields: [row.min === null ? "min" : "max"] })
  if (edge === "order") errors.push({ message: m.equipment_passband_error_edges(), fields: ["min", "max"] })
  if (!typed && centre === null) errors.push({ message: m.common_enter_number(), fields: ["centre"] })
  if (!typed && fwhm === null) errors.push({ message: m.common_enter_number(), fields: ["fwhm"] })
  const limits = PASSBAND_LIMITS
  const nm = formatMaxDecimals
  if (centre !== null && (centre < limits.centreMinNm || centre > limits.centreMaxNm)) {
    errors.push({ message: m.equipment_passband_error_centre({ min: nm(limits.centreMinNm, 1), max: nm(limits.centreMaxNm, 1) }), fields: typed ? ["min", "max"] : ["centre"] })
  }
  if (fwhm !== null && (fwhm < limits.fwhmMinNm || fwhm > limits.fwhmMaxNm)) {
    errors.push({ message: m.equipment_passband_error_width({ min: nm(limits.fwhmMinNm, 1), max: nm(limits.fwhmMaxNm, 1) }), fields: typed ? ["min", "max"] : ["fwhm"] })
  }
  const passband = centre !== null && fwhm !== null && errors.length === 0 ? { centreNm: round3(centre), fwhmNm: round3(fwhm) } : null
  const estimate = passband !== null && (passband.centreNm < limits.modelTunedCentreMinNm || passband.centreNm > limits.modelTunedCentreMaxNm)
  return { passband, errors, estimate }
}

/** Every row resolved, with the overlaps and the messages that block Save. */
export function resolvePassbands(draft: PassbandsDraft, m: Messages): ResolvedPassbands {
  const rows = draft.rows.map((row) => resolveRow(m, row, draft.edges))
  const errors = rows.flatMap((row, i) => row.errors.map((e) => m.equipment_passband_error_row({ n: i + 1, error: e.message })))
  if (draft.rows.length === 0) errors.push(m.equipment_passband_error_none())
  if (draft.rows.length > PASSBAND_LIMITS.maxPassbands) errors.push(m.equipment_passband_error_many({ max: PASSBAND_LIMITS.maxPassbands }))
  const spans = rows.map((row) => (row.passband ? [row.passband.centreNm - row.passband.fwhmNm / 2, row.passband.centreNm + row.passband.fwhmNm / 2] : null))
  const overlaps: [number, number][] = []
  for (let i = 0; i < spans.length; i++) {
    for (let j = i + 1; j < spans.length; j++) {
      const a = spans[i]
      const b = spans[j]
      if (a && b && (a[0] as number) < (b[1] as number) && (b[0] as number) < (a[1] as number)) overlaps.push([i, j])
    }
  }
  return { rows, passbands: rows.flatMap((row) => (row.passband ? [row.passband] : [])), overlaps, errors }
}

/** The display name and width of a stored passband, as the summary reads it: "Ha 7 nm", "L 400 to 700 nm", "790 nm (10 nm)". */
function passbandText(m: Messages, passband: Passband): string {
  const nm = formatMaxDecimals
  const window = BROADBAND.find((named) => near(named.passband.centreNm, passband.centreNm) && near(named.passband.fwhmNm, passband.fwhmNm))
  if (window) return m.equipment_passband_range_item({ name: window.name, from: nm(passband.centreNm - passband.fwhmNm / 2, 1), to: nm(passband.centreNm + passband.fwhmNm / 2, 1) })
  const line = STANDARD_LINES.find((candidate) => near(candidate.centreNm, passband.centreNm))
  const width = nm(passband.fwhmNm, 1)
  return line ? m.equipment_passband_item({ name: line.name, width }) : m.equipment_passband_item_custom({ centre: nm(passband.centreNm, 1), width })
}

/** A filter's read-only passband summary, "Ha 7 nm + OIII 7 nm"; empty for a filter with none. */
export function passbandSummary(m: Messages, passbands: readonly Passband[] | undefined): string {
  return (passbands ?? []).map((passband) => passbandText(m, passband)).join(" + ")
}

/**
 * The passbands an unknown FILTER value starts from: the standard filter
 * whose aliases name it, else the built-in filter it is an alias of (compared
 * as the library does: trimmed, NFC, lowercase). A value no alias names starts
 * with no passband.
 */
export function guessPassbands(value: string, builtIn: readonly BuiltInFilter[]): PassbandsDraft {
  const key = value.normalize("NFC").trim().toLowerCase()
  const standard = STANDARD_FILTERS.find((filter) => (filter.aliases as readonly string[]).includes(key))
  if (standard) return pickStandard(standard.id, { standard: CUSTOM, edges: false, rows: [] })
  const named = builtIn.find((filter) => [...filter.seededAliases, ...filter.userAliases].includes(key))
  const passband = NAMED_PASSBANDS.find((candidate) => candidate.name === named?.name)?.passband
  return { standard: CUSTOM, edges: false, rows: passband ? [rowOf(passband)] : [] }
}
