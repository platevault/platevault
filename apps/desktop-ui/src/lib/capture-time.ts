/**
 * Capture times as the core reads DATE-OBS, shown in the viewer's zone with the zone
 * named. Shared by the Review table and Inspector and the session picker.
 * An offsetless DATE-OBS is UTC (FITS standard 4.0, 9.1.1: UTC unless TIMESYS says otherwise).
 */
import { formatLocalDateTime, formatLocalTime } from "@/lib/format"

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

/** A frame's capture time in the viewer's zone, zone named; "–" when DATE-OBS is absent or does not parse. */
export function localCaptureTime(dateObs: string | null | undefined): string {
  const t = captureInstant(dateObs)
  return Number.isNaN(t) ? "–" : formatLocalTime(new Date(t).toISOString())
}

/** A session's start (an ISO instant from earliestInstant) in the viewer's zone, zone named; "–" when none. */
export function startText(startAt: string | null): string {
  return startAt ? formatLocalDateTime(startAt) : "–"
}

