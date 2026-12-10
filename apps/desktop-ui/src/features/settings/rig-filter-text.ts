/**
 * The text rules of Settings › Equipment › Edit filters…: the one-line fields
 * show a saved name or FILTER value with `\\`, `\n` and `\r` escapes (and
 * `\,` inside a value), so editing it never drops a line break. Only those
 * escapes are read back; a backslash before any other character stays as
 * typed. Names are trimmed as the library's writer trims them (Rust's
 * `str::trim`); `__fixtures__/writer-text-rules.json`, written by the Rust
 * model's tests, holds that trim set and `rig-filter-text.test.ts` checks
 * `rustTrim` against it. FILTER values are not keyed here: whether a typed
 * list changes a saved one is asked of the library
 * (`library_normalize_filter_values`), since its Unicode tables can differ
 * from the webview's.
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

/** The escapes a name reads back; any other `\x` stays as typed. */
const NAME_ESCAPES: Record<string, string> = { "\\": "\\", n: "\n", r: "\r" }
/** A FILTER value's escapes: a name's, and `\,` for a comma inside a value. */
const VALUE_ESCAPES: Record<string, string> = { ...NAME_ESCAPES, ",": "," }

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

/**
 * The inverse of `formatName` and `formatValues`: each escape in `escapes`
 * read back in one pass; a backslash before any other character, or at the
 * end, kept with it, so typed or pasted `Ha\X` stays `Ha\X`.
 */
function unescapeText(text: string, escapes: Record<string, string>, split: boolean): string[] {
  const parts: string[] = []
  let current = ""
  for (let i = 0; i < text.length; i++) {
    const c = text.charAt(i)
    const decoded = c === "\\" ? escapes[text.charAt(i + 1)] : undefined
    if (decoded !== undefined) {
      i += 1
      current += decoded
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
  return rustTrim(unescapeText(text, NAME_ESCAPES, false)[0] ?? "")
}

/**
 * The inverse of `formatValues` for what the user typed: each value
 * unescaped, as typed. `library_normalize_filter_values` then gives the list
 * as the library would save it (trimmed, empty values dropped, a repeated
 * key kept at its first spelling).
 */
export function parseValues(text: string): string[] {
  return unescapeText(text, VALUE_ESCAPES, true)
}
