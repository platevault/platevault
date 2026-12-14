// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The name a group is offered under (PRJ-FR-27, D-W95). It follows the
 * Library's own rule (`project_groups.rs`): the first candidate whose name and
 * folder no group already uses.
 *
 * - new group, first on its rig: the rig's name, then "<Rig> · Framing N"
 * - split: "<Rig> · N" from 2 up
 *
 * shortcut: the folder comparison skips the Library's length cap and reserved-name check; the Library still refuses a true clash, so an exotic name fails loudly instead of saving.
 */

/**
 * The folder a name turns into: a port of the Library's `layout::token`
 * (crates/platevault-core/src/layout.rs:132-145) and `layout::name_key`
 * (layout.rs:241). It keeps ASCII letters, digits and "(", ")", "."; maps
 * whitespace, "-", "_" and ":" to one "-"; drops every other character, "+" included.
 */
function folderKey(name: string): string {
  let token = ""
  for (const c of name.normalize("NFC").replace(/[\p{Cc}\p{Cf}]/gu, "").normalize("NFKD")) {
    const mapped = /^[A-Za-z0-9().]$/.test(c) ? c : /^[\s\-_:]$/u.test(c) ? "-" : ""
    if (mapped && !(mapped === "-" && token.endsWith("-"))) token += mapped
  }
  return token.replace(/^[-.]+|[-.]+$/g, "").normalize("NFC").toLowerCase()
}

function firstFree(taken: readonly string[], candidates: Iterable<string>): string {
  const keys = new Set(taken.flatMap((name) => [name.normalize("NFC").toLowerCase(), folderKey(name)]))
  for (const candidate of candidates) {
    if (!keys.has(candidate.normalize("NFC").toLowerCase()) && !keys.has(folderKey(candidate))) return candidate
  }
  return ""
}

function numbered(from: number, label: (n: number) => string): string[] {
  return Array.from({ length: 1000 }, (_, i) => label(from + i))
}

/** `taken`: every group name in the Project; `groupsOnRig`: how many of those are on the rig. */
export function defaultGroupName(kind: "new-group" | "split", rigName: string, groupsOnRig: number, taken: readonly string[]): string {
  if (kind === "split") return firstFree(taken, numbered(2, (n) => `${rigName} · ${n}`))
  const first = groupsOnRig === 0 ? [rigName] : []
  return firstFree(taken, [...first, ...numbered(Math.max(groupsOnRig, 1) + 1, (n) => `${rigName} · Framing ${n}`)])
}

