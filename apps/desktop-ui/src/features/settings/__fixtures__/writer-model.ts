/**
 * The library writer's FILTER value rules, as the test host plays them: the
 * comparison key (trimmed, NFC, lowercased) and the list a save keeps. These
 * use this runtime's Unicode tables, which `rig-filter-text.test.ts` checks
 * against the Rust writer's keys in `writer-text-rules.json`. A test can add
 * `fold` pairs to play a writer whose Unicode tables are newer than the
 * webview's: the dialog must then still follow the writer, since it asks the
 * library (`library_normalize_filter_values`) and never keys values itself.
 */
import { rustTrim } from "../rig-filter-text"

/** The writer's comparison key, with `fold` mapping characters this runtime keeps apart. */
export function filterKey(value: string, fold: ReadonlyMap<string, string> = new Map()): string {
  const key = rustTrim(value).normalize("NFC").toLowerCase()
  return fold.size === 0 ? key : Array.from(key, (c) => fold.get(c) ?? c).join("")
}

/** Values as the writer saves them: trimmed, empties dropped, a repeated key kept at its first spelling. */
export function normalizeValues(values: readonly string[], fold: ReadonlyMap<string, string> = new Map()): string[] {
  const keys = new Set<string>()
  return values.map(rustTrim).filter((value) => {
    const key = filterKey(value, fold)
    if (key === "" || keys.has(key)) return false
    keys.add(key)
    return true
  })
}
