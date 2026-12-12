// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The name a new group is offered under (PRJ-FR-27, D-W95). The Library names
 * a split the same way when no name is sent, so the prefill shows what an
 * empty field would produce.
 *
 * - new group, first on its rig: the rig's name
 * - new group, later on the rig: "<Rig> · Framing N"
 * - split: "<Rig> · N"
 *
 * N is one more than the groups already on the rig.
 * shortcut: a mosaic panel's "Panel N" is not offered here, because the dialog only creates framings; panels are set on an existing group.
 */
export function defaultGroupName(kind: "new-group" | "split", rigName: string, groupsOnRig: number): string {
  if (kind === "split") return `${rigName} · ${groupsOnRig + 1}`
  return groupsOnRig === 0 ? rigName : `${rigName} · Framing ${groupsOnRig + 1}`
}
