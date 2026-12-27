// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The name a group is offered under (PRJ-FR-27, D-W95). The first candidate
 * whose name and folder no group already uses, by the keys the Library
 * answers (`projectGroupNameKeys`): this file holds no normaliser.
 *
 * - new group, first on its rig: the rig's name, then "<Rig> · Framing N"
 * - split: "<Rig> · N" from 2 up
 *
 * shortcut: only the first CANDIDATE_COUNT candidates are asked about; a Project with that many groups on one rig is offered no name and the Library names the group.
 */
import type { GroupNameKeys } from "@/api/ipc"

const CANDIDATE_COUNT = 100

/** The names to try, best first. `groupsOnRig`: how many of the Project's groups are on the rig. */
export function candidateNames(kind: "new-group" | "split", rigName: string, groupsOnRig: number): string[] {
  const numbered = (from: number, label: (n: number) => string) => Array.from({ length: CANDIDATE_COUNT }, (_, i) => label(from + i))
  if (kind === "split") return numbered(2, (n) => `${rigName} · ${n}`)
  const first = groupsOnRig === 0 ? [rigName] : []
  return [...first, ...numbered(Math.max(groupsOnRig, 1) + 1, (n) => `${rigName} · Framing ${n}`)]
}

/**
 * The first candidate whose keys no taken name holds, as the Library would
 * compare them: a name key and a folder key each clash with either kind of
 * key. `candidateKeys` and `takenKeys` answer `candidates` and the taken names
 * in order; a candidate the Library refused (`null`) is skipped. "" when none is free.
 */
export function firstFree(candidates: readonly string[], candidateKeys: readonly (GroupNameKeys | null)[], takenKeys: readonly (GroupNameKeys | null)[]): string {
  const held = new Set(takenKeys.flatMap((keys) => (keys ? [keys.nameKey, keys.folderKey] : [])))
  const index = candidateKeys.findIndex((keys) => keys !== null && !held.has(keys.nameKey) && !held.has(keys.folderKey))
  return candidates[index] ?? ""
}
