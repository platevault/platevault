// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// A Project's scoped History lists every kind the scoped library query can
// return; none drops out of the rows (astro_plan-zcshh, PR #2438 r3).
import { describe, expect, it } from "vitest"
import type { ActivityKind, ActivityOperation } from "@/api/ipc"
import { m } from "@/paraglide/messages.js"
import { activityEntries } from "./activity-page"

const PROJECT = "7a3c51e0-0064-5000-8000-0000000000aa"

function row(kind: ActivityKind, over: Partial<ActivityOperation> = {}): ActivityOperation {
  return { id: `op-${kind}`, kind, status: "succeeded", startedAt: "2026-12-11T08:00:00Z", settledAt: "2026-12-11T08:00:00Z", itemOutcomes: [], progress: null, reasons: [], action: null, subject: { kind: "project", id: PROJECT, label: "NGC 7000" }, retry: null, lineage: null, change: null, actor: "user", ...over }
}

// The kinds `read_activity_feed` returns for a Project: its transfers and archives, its Activity records and its View repoints (activity_feed.rs `page_keys`).
const SCOPED_KINDS: ActivityKind[] = ["transfer", "project_archive", "refusal", "failed_save", "settings_edit", "view_repoint"]

describe("scoped History entries", () => {
  it("renders a view_repoint row with its Project ID", () => {
    const entries = activityEntries(m, [], [], [], new Map(), [row("view_repoint")])
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ id: "view_repoint:op-view_repoint", project: PROJECT })
    expect(entries[0]!.entity).toContain(PROJECT)
  })

  it.each(SCOPED_KINDS)("renders a row for a scoped %s operation", (kind) => {
    const entries = activityEntries(m, [], [], [], new Map(), [row(kind, { action: "naming_save" })])
    expect(entries).toHaveLength(1)
    expect(entries[0]!.project).toBe(PROJECT)
  })

  it("renders all scoped kinds together, one row each", () => {
    const entries = activityEntries(m, [], [], [], new Map(), SCOPED_KINDS.map((kind) => row(kind, { action: "naming_save" })))
    expect(entries).toHaveLength(SCOPED_KINDS.length)
  })
})
