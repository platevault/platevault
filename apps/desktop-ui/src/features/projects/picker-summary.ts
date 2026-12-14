/**
 * The picker's summary of the selection (066 VSEL-FR-08/09, J21 S6/S8):
 * included frames and integration by channel, by group and for the Project,
 * each logical capture once. A frame is included when a copy is Available now
 * and the Library has it Usable, as the build admits it; Unusable and
 * Unreviewed stay counted beside it. A session with a frame that has no live
 * copy is an unresolved input: its last-observed frames are named, never
 * counted as verified.
 */
import { integrationS, type PickerRow } from "./session-picker-model"

export interface Totals {
  frames: number
  /** Null when a counted session has no exposure. */
  seconds: number | null
}

export interface Unresolved {
  row: PickerRow
  /** Logical captures with no live copy: last-observed only. */
  lastObserved: number
}

export interface PickerSummary {
  sessions: number
  total: Totals
  byChannel: { channel: string | null; totals: Totals }[]
  /** By rig: the group a session joins is known only once it is added. */
  byRig: { rigId: string; totals: Totals }[]
  unusable: number
  unreviewed: number
  unresolved: Unresolved[]
}

const add = (a: Totals, frames: number, seconds: number | null): Totals => ({ frames: a.frames + frames, seconds: a.seconds === null || seconds === null ? null : a.seconds + seconds })

type Capture = PickerRow["captures"][number]

/**
 * Each row's own captures: a logical capture held by several selected sessions
 * enters once, verified when any holder has a live copy, on the first holder
 * with it live (else the first holder). Row order changes no count.
 */
function ownCaptures(rows: readonly PickerRow[]): Map<PickerRow, Capture[]> {
  const live = new Set(rows.flatMap((r) => r.captures.filter((c) => c.verified).flatMap((c) => c.copies)))
  const taken = new Set<string>()
  const owned = new Map<PickerRow, Capture[]>(rows.map((r) => [r, []]))
  const claim = (row: PickerRow, c: Capture) => {
    if (c.copies.some((id) => taken.has(id))) return
    for (const id of c.copies) taken.add(id)
    owned.get(row)!.push({ ...c, verified: c.verified || c.copies.some((id) => live.has(id)) })
  }
  for (const row of rows) for (const c of row.captures) if (c.verified) claim(row, c)
  for (const row of rows) for (const c of row.captures) claim(row, c)
  return owned
}

export function pickerSummary(rows: readonly PickerRow[]): PickerSummary {
  let total: Totals = { frames: 0, seconds: 0 }
  const channels = new Map<string | null, Totals>()
  const rigs = new Map<string, Totals>()
  let unusable = 0
  let unreviewed = 0
  const unresolved: Unresolved[] = []
  const owned = ownCaptures(rows)
  for (const row of rows) {
    const own = owned.get(row)!
    const live = own.filter((c) => c.verified)
    const frames = live.filter((c) => c.quality === "usable").length
    const seconds = integrationS(row, frames)
    total = add(total, frames, seconds)
    channels.set(row.channel, add(channels.get(row.channel) ?? { frames: 0, seconds: 0 }, frames, seconds))
    rigs.set(row.rigId, add(rigs.get(row.rigId) ?? { frames: 0, seconds: 0 }, frames, seconds))
    unusable += live.filter((c) => c.quality === "unusable").length
    unreviewed += live.filter((c) => c.quality !== "usable" && c.quality !== "unusable").length
    const lastObserved = own.length - live.length
    if (lastObserved > 0) unresolved.push({ row, lastObserved })
  }
  const byName = (a: string | null, b: string | null) => (a ?? "").localeCompare(b ?? "")
  return {
    sessions: rows.length,
    total,
    byChannel: [...channels].map(([channel, totals]) => ({ channel, totals })).sort((a, b) => byName(a.channel, b.channel)),
    byRig: [...rigs].map(([rigId, totals]) => ({ rigId, totals })),
    unusable,
    unreviewed,
    unresolved,
  }
}
