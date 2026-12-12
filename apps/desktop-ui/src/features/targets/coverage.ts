/**
 * A Target's library coverage on its page (LIB-FR-08): captured, usable and
 * Unreviewed integration per channel, as `library_target_coverage` counts
 * them. Usable and Unreviewed come only from library-scope decisions; the
 * library computes every total and this module only sums its contributions
 * by channel. A channel any of whose contributions is not available reads
 * Offline beside its totals, which count its last-observed values.
 */
import type { TargetCoverage } from "@/api/ipc"
import { formatHours } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

export interface ChannelTotals {
  channel: string | null
  captured: number | null
  usable: number | null
  unreviewed: number | null
  /** Some contribution is offline, missing or unreadable. */
  unavailable: boolean
  /** The distinct sessions behind the channel, in the library's order. */
  sessionIds: string[]
}

const add = (total: number | null, seconds: number | null) => (seconds === null ? total : (total ?? 0) + seconds)

/** The coverage's contributions summed per channel, in the order the library lists them. */
export function coverageByChannel(coverage: TargetCoverage | null | undefined): ChannelTotals[] {
  const channels = new Map<string | null, ChannelTotals>()
  for (const c of coverage?.contributions ?? []) {
    const entry = channels.get(c.channel) ?? { channel: c.channel, captured: null, usable: null, unreviewed: null, unavailable: false, sessionIds: [] }
    entry.captured = add(entry.captured, c.capturedSeconds)
    entry.usable = add(entry.usable, c.usableSeconds)
    entry.unreviewed = add(entry.unreviewed, c.unreviewedSeconds)
    entry.unavailable ||= c.availability !== "available"
    if (!entry.sessionIds.includes(c.sessionId)) entry.sessionIds.push(c.sessionId)
    channels.set(c.channel, entry)
  }
  return [...channels.values()]
}

/** "Captured 1h30 · Usable 40m · Unreviewed 20m", with "· Offline" when a contribution is not available. */
export function channelCoverageText(m: Messages, c: ChannelTotals): string {
  const hours = (seconds: number | null) => (seconds === null ? "–" : formatHours(seconds))
  const parts = [`${m.coverage_captured()} ${hours(c.captured)}`, `${m.status_usable()} ${hours(c.usable)}`, `${m.status_unreviewed()} ${hours(c.unreviewed)}`]
  if (c.unavailable) parts.push(m.status_offline())
  return parts.join(" · ")
}

/**
 * Each session the coverage names once, in the library's order. A session is
 * `available` when some copy of it is: an offline-only session still counts
 * toward captured time but is never offered as an input (J20 S1, LIB-FR-08).
 */
export function coverageSessions(coverage: TargetCoverage | null | undefined): { sessionId: string; available: boolean }[] {
  const seen = new Map<string, { sessionId: string; available: boolean }>()
  for (const c of coverage?.contributions ?? []) {
    const entry = seen.get(c.sessionId) ?? { sessionId: c.sessionId, available: false }
    entry.available ||= c.availability === "available"
    seen.set(c.sessionId, entry)
  }
  return [...seen.values()]
}

export interface CoverageCopy {
  sessionId: string
  locationId: string
  channels: string[]
  /** Some contribution of this session at this location is available. */
  available: boolean
  /** The latest observation behind these contributions, as the library recorded it. */
  lastObservedAt: string
}

/** One entry per session and location the coverage names, so an offline copy reads apart from an available one (LIB-FR-08). */
export function coverageCopies(coverage: TargetCoverage | null | undefined): CoverageCopy[] {
  const seen = new Map<string, CoverageCopy>()
  for (const c of coverage?.contributions ?? []) {
    const key = `${c.sessionId}|${c.locationId}`
    const entry = seen.get(key) ?? { sessionId: c.sessionId, locationId: c.locationId, channels: [], available: false, lastObservedAt: c.lastObservedAt }
    entry.available ||= c.availability === "available"
    if (c.lastObservedAt > entry.lastObservedAt) entry.lastObservedAt = c.lastObservedAt
    const channel = c.channel ?? "–"
    if (!entry.channels.includes(channel)) entry.channels.push(channel)
    seen.set(key, entry)
  }
  return [...seen.values()]
}
