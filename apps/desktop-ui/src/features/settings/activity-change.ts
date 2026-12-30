// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// A settings edit's before/after snapshots, read as the words a person would
// use ("Locations: Added: Captures"), never as the stored JSON (rc.4 F-4, F-31).
import type { Messages } from "@/lib/i18n"

type Json = Record<string, unknown>

const isObject = (value: unknown): value is Json => typeof value === "object" && value !== null && !Array.isArray(value)

const parse = (text: string): unknown => {
  try {
    return JSON.parse(text)
  } catch {
    return undefined
  }
}

const PART: Record<string, (m: Messages) => string> = {
  locations: (m) => m.activity_part_locations(),
  defaultArchive: (m) => m.location_default_archive(),
  equipment: (m) => m.activity_part_equipment(),
  cameras: (m) => m.activity_part_cameras(),
  telescopes: (m) => m.activity_part_telescopes(),
  reducers: (m) => m.activity_part_reducers(),
  filters: (m) => m.activity_part_filters(),
  rigVersions: (m) => m.activity_part_rigVersions(),
  rigFilters: (m) => m.activity_part_rigFilters(),
  rigFilterLists: (m) => m.activity_part_rigFilterLists(),
  hiddenFilters: (m) => m.activity_part_hiddenFilters(),
  sites: (m) => m.settings_sites(),
  default: (m) => m.status_default_site(),
}

/** `camelCase` as lowercase words, for a part this build has no label for. */
const words = (key: string) => key.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase()
const partName = (m: Messages, key: string) => (Object.hasOwn(PART, key) ? PART[key]!(m) : words(key))

const rowsOf = (value: unknown): Json[] | null => (Array.isArray(value) && value.every(isObject) ? (value as Json[]) : null)
const nameOf = (row: Json) => {
  for (const key of ["name", "label", "model", "title"]) {
    const value = row[key]
    if (typeof value === "string" && value !== "") return value
  }
  return null
}
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b)

/** Names of the rows, with the unnamed ones counted. */
function list(m: Messages, rows: Json[]): string {
  const names = rows.map(nameOf).filter((name): name is string => name !== null)
  const unnamed = rows.length - names.length
  return [...names, ...(unnamed > 0 ? [m.activity_change_unnamed({ n: String(unnamed) })] : [])].join(", ")
}

function rowChanges(m: Messages, before: Json[], after: Json[]): string {
  const key = (row: Json, index: number) => (row.id === undefined ? `#${index}` : String(row.id))
  const old = new Map(before.map((row, i) => [key(row, i), row]))
  const now = new Map(after.map((row, i) => [key(row, i), row]))
  const added = [...now].filter(([id]) => !old.has(id)).map(([, row]) => row)
  const removed = [...old].filter(([id]) => !now.has(id)).map(([, row]) => row)
  const changed = [...now].filter(([id, row]) => old.has(id) && !same(old.get(id), row)).map(([, row]) => row)
  return [
    added.length > 0 ? m.activity_change_added({ names: list(m, added) }) : "",
    removed.length > 0 ? m.activity_change_removed({ names: list(m, removed) }) : "",
    changed.length > 0 ? m.activity_change_changed({ names: list(m, changed) }) : "",
  ]
    .filter(Boolean)
    .join("; ")
}

/**
 * What a settings edit did, in words. A snapshot is an object of named parts:
 * a part that is a list of rows reads as the rows added, removed and changed
 * (by name); any other differing part reads as "<part> changed". Anything that
 * is not such a snapshot (a plain value) reads as `before → after`.
 */
export function describeChange(m: Messages, before: string, after: string): string {
  const [was, now] = [parse(before), parse(after)]
  // A snapshot that is itself a list of rows (application profiles) reads as the rows added, removed and changed.
  const [listWas, listNow] = [rowsOf(was), rowsOf(now)]
  if (listWas && listNow) {
    const what = rowChanges(m, listWas, listNow)
    if (what) return what
  }
  if (!isObject(was) || !isObject(now)) return m.activity_change({ before, after })
  return [...new Set([...Object.keys(was), ...Object.keys(now)])]
    .filter((key) => !same(was[key], now[key]))
    .map((key) => {
      const part = partName(m, key)
      const [a, b] = [rowsOf(was[key] ?? []), rowsOf(now[key] ?? [])]
      const what = a && b ? rowChanges(m, a, b) : ""
      return what ? m.activity_change_section({ part, what }) : m.activity_change_part_changed({ part })
    })
    .join("; ")
}
