/**
 * IANA time zones for the site editor, all offline: the webview's own zone
 * list, and a suggestion for a new site from the computer's zone.
 *
 * No bundled coordinate-to-zone table exists in the app, so a site's zone is
 * suggested only when the computer's zone is plausibly the site's: its UTC
 * offset is within one hour of the site's longitude (15° per hour). Anything
 * else is left for the user to choose.
 */

const FALLBACK = ["UTC"]
const NEAR_HOURS = 1

/** Every zone id the webview knows, sorted; `UTC` alone where the engine cannot list them. */
export function zoneIds(): string[] {
  const supported = (Intl as { supportedValuesOf?: (key: string) => string[] }).supportedValuesOf
  const ids = supported ? supported("timeZone") : FALLBACK
  return ids.includes("UTC") ? ids : [...ids, "UTC"].sort()
}

/** The computer's zone id, or null when the engine does not name one. */
export function machineZone(): string | null {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || null
}

/** `zone`'s offset from UTC in minutes at `at`, or null for an id the engine rejects. */
export function offsetMinutes(zone: string, at: Date): number | null {
  try {
    const part = new Intl.DateTimeFormat("en-US", { timeZone: zone, timeZoneName: "longOffset" }).formatToParts(at).find((p) => p.type === "timeZoneName")
    const match = /^GMT(?:([+-])(\d{2}):(\d{2}))?$/.exec(part?.value ?? "")
    if (!match) return null
    if (!match[1]) return 0
    return (match[1] === "-" ? -1 : 1) * (Number(match[2]) * 60 + Number(match[3]))
  } catch {
    return null
  }
}

/**
 * The zone's offset without daylight saving: the lower of its January and July
 * offsets in `at`'s year, so the answer does not change with the season.
 * shortcut: assumes DST adds time; a zone with negative DST would read high.
 */
function standardOffsetMinutes(zone: string, at: Date): number | null {
  const year = at.getUTCFullYear()
  const jan = offsetMinutes(zone, new Date(Date.UTC(year, 0, 1, 12)))
  const jul = offsetMinutes(zone, new Date(Date.UTC(year, 6, 1, 12)))
  return jan === null || jul === null ? null : Math.min(jan, jul)
}

/**
 * The computer's zone when it lies within an hour of the longitude's solar
 * zone, else null. `machine` and `at` are parameters so a test can fix them.
 */
export function suggestZone(longitudeDeg: number | null, machine: string | null = machineZone(), at: Date = new Date()): string | null {
  if (longitudeDeg === null || !Number.isFinite(longitudeDeg) || machine === null) return null
  const offset = standardOffsetMinutes(machine, at)
  if (offset === null) return null
  return Math.abs(offset / 60 - longitudeDeg / 15) <= NEAR_HOURS ? machine : null
}
