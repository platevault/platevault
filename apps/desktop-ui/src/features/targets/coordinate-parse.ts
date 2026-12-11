/**
 * Parse a typed RA or Dec into degrees. Accepts plain decimals (degrees) and
 * sexagesimal: `00h42m44.3s`, `00:42:44.3`, `0 42 44.3`, `+41°16′9″`, `41d16'9"`.
 * RA written with h/m/s or several parts is hours; Dec is degrees.
 * Returns null for anything else, including minutes or seconds of 60 or more.
 */
const MARKS = /[hdms:°º′″'"’‘ʹʺ]/gi
const NUMBER = /^(\d+\.?\d*|\.\d+)$/

interface Parsed {
  negative: boolean
  parts: number[]
  hours: boolean
}

function read(text: string): Parsed | null {
  const trimmed = text.trim()
  const negative = /^[-−]/.test(trimmed)
  const body = trimmed.replace(/^[+\-−]/, "")
  const tokens = body.replace(MARKS, " ").trim().split(/\s+/)
  if (tokens.length > 3 || !tokens.every((t) => NUMBER.test(t))) return null
  // Only the last part may carry a fraction.
  if (tokens.slice(0, -1).some((t) => t.includes("."))) return null
  const parts = tokens.map(Number)
  const [, minutes = 0, seconds = 0] = parts
  if (minutes >= 60 || seconds >= 60) return null
  return { negative, parts, hours: /h/i.test(body) }
}

function degrees({ parts }: Parsed): number {
  const [d = 0, m = 0, s = 0] = parts
  return d + m / 60 + s / 3600
}

/** RA in degrees: one plain number is degrees; `h`/`m`/`s` or several parts are hours. */
export function parseRa(text: string): number | null {
  const parsed = read(text)
  if (!parsed || parsed.negative) return null
  return degrees(parsed) * (parsed.hours || parsed.parts.length > 1 ? 15 : 1)
}

/** Dec in degrees; the sign applies to the whole value, so `-00:30:00` is −0.5. */
export function parseDec(text: string): number | null {
  const parsed = read(text)
  if (!parsed) return null
  return parsed.negative ? -degrees(parsed) : degrees(parsed)
}
