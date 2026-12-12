// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The name a group is offered under (PRJ-FR-27, D-W95). It follows the
 * Library's own rule (`project_groups.rs`): the first candidate whose name and
 * folder no group already uses.
 *
 * - new group, first on its rig: the rig's name, then "<Rig> · Framing N"
 * - split: "<Rig> · N" from 2 up
 * - mosaic panel: "Panel N", the number the group's name carries when free, else the next free one
 *
 * shortcut: the folder comparison approximates `layout::folder_token` (accents, separators, case); the Library still refuses a true clash, so an exotic name fails loudly instead of saving.
 */

/** The folder a name turns into, close to `folder_token` + `name_key`. */
function folderKey(name: string): string {
  return name
    .normalize("NFKD")
    .replace(/\p{M}/gu, "")
    .replace(/[^\p{L}\p{N}().-]+/gu, "-")
    .replace(/-{2,}/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "")
    .toLowerCase()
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

/** The N of a "Panel N" in `name`, as NINA's mosaic names carry it. */
function panelNumber(name: string): number | null {
  const found = /panel[\s_#-]*(\d+)/i.exec(name)
  const n = found ? Number.parseInt(found[1]!, 10) : 0
  return n > 0 ? n : null
}

/** `taken`: the other groups' names; `panels`: how many other groups are panels. */
export function defaultPanelName(groupName: string, taken: readonly string[], panels: number): string {
  const hinted = panelNumber(groupName)
  const hint = hinted ? [`Panel ${hinted}`] : []
  return firstFree(taken, [...hint, ...numbered(panels + 1, (n) => `Panel ${n}`)])
}
