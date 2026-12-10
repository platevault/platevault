/**
 * The text rules of Settings › Equipment › Edit filters…, matching the
 * library's writer (`normalize_rig_filters` in `platevault-model`): what the
 * dialog compares and sends is what the library would save. The one-line
 * fields show a saved name or FILTER value with `\\`, `\n` and `\r` escapes,
 * so editing it never drops a line break. `__fixtures__/writer-text-rules.json`,
 * written by the Rust model's tests, holds the writer's trim set and
 * comparison keys; `rig-filter-text.test.ts` checks these against it.
 */

/**
 * FILTER values as one editable text: `, ` between values; `\` and `,` inside
 * a value escaped with `\`, and a line break as `\n` or `\r`, so the one-line
 * field, which drops line breaks, keeps every value as saved.
 */
export function formatValues(values: readonly string[]): string {
  return values.map((value) => value.replace(/[\\,\n\r]/g, escapeChar)).join(", ")
}

/** A name as one editable line: `\` escaped with `\`, a line break as `\n` or `\r`. */
export function formatName(name: string): string {
  return name.replace(/[\\\n\r]/g, escapeChar)
}

/** One pass over every escaped character, so no escape is read again as text. */
const ESCAPE: Record<string, string> = { "\\": "\\\\", ",": "\\,", "\n": "\\n", "\r": "\\r" }

function escapeChar(c: string): string {
  return ESCAPE[c] ?? c
}

const ESCAPED: Record<string, string> = { n: "\n", r: "\r" }

/**
 * Trim as the writer does: Rust's `str::trim`, which strips Unicode `White_Space`.
 * JavaScript's `trim` differs: it also strips U+FEFF and keeps U+0085, so a
 * saved `"\uFEFFHa"` would read back as `"Ha"`.
 */
const RUST_WHITESPACE = "\\u0009-\\u000D\\u0020\\u0085\\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000"
const RUST_TRIM = new RegExp(`^[${RUST_WHITESPACE}]+|[${RUST_WHITESPACE}]+$`, "g")

export function rustTrim(text: string): string {
  return text.replace(RUST_TRIM, "")
}

/** The library's comparison key for a FILTER value: trimmed, NFC-normalized, lowercased. */
export function filterKey(value: string): string {
  return rustTrim(value).normalize("NFC").toLowerCase()
}

/** The inverse of `formatName`: `\n`, `\r` and `\\` unescaped, any other `\x` read as `x`. */
function unescapeText(text: string, split: boolean): string[] {
  const parts: string[] = []
  let current = ""
  for (let i = 0; i < text.length; i++) {
    const c = text.charAt(i)
    if (c === "\\" && i + 1 < text.length) {
      i += 1
      const next = text.charAt(i)
      current += ESCAPED[next] ?? next
    } else if (split && c === ",") {
      parts.push(current)
      current = ""
    } else current += c
  }
  parts.push(current)
  return parts
}

/** A typed name as the library saves it: unescaped, then trimmed. */
export function parseName(text: string): string {
  return rustTrim(unescapeText(text, false)[0] ?? "")
}

/** Values as the library saves them: trimmed, empties dropped, a repeated key kept at its first spelling. */
export function normalizeValues(values: readonly string[]): string[] {
  const keys = new Set<string>()
  return values.map(rustTrim).filter((value) => {
    const key = filterKey(value)
    if (key === "" || keys.has(key)) return false
    keys.add(key)
    return true
  })
}

/** The inverse of `formatValues` for what the user typed, normalized as the library saves it. */
export function parseValues(text: string): string[] {
  return normalizeValues(unescapeText(text, true))
}
