// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from "vitest"
import { handle, misses } from "./census-host"

describe("census mock host", () => {
  it("records an unanswered pix_ command as a miss before it rejects", async () => {
    await expect(Promise.resolve(handle("pix_no_such_command", {}))).rejects.toBeDefined()
    expect(misses.has("pix_no_such_command")).toBe(true)
  })

  it("answers a known pix_ command without a miss", async () => {
    await Promise.resolve(handle("pix_session_intake", {}))
    expect(misses.has("pix_session_intake")).toBe(false)
  })

  it("answers prepare_profiles with one selectable application beside the unchosen default", async () => {
    const profiles = (await Promise.resolve(handle("prepare_profiles", {}))) as { id: string; kind: string }[]
    expect(profiles.map((p) => p.kind)).toEqual(["wbpp"])
  })

  it("answers rig_filters_get with the seeded Rig, as the binding requires", async () => {
    const rig = (await Promise.resolve(handle("rig_filters_get", { equipmentId: "rig-1" }))) as { equipment: { id: string } } | null
    expect(rig?.equipment.id).toBe("rig-1")
  })

  it("answers project_plan_criteria with an effective override revision of 0 for an unsaved override", async () => {
    const read = (await Promise.resolve(handle("project_plan_criteria", {}))) as { revision: number; effective: { overrideRevision: number | null } }
    expect(read.revision).toBe(0)
    expect(read.effective.overrideRevision).toBe(read.revision)
  })

  it("refuses rig_filters_get for unknown equipment, as the real host does", () => {
    expect(() => handle("rig_filters_get", { equipmentId: "no-such-rig" })).toThrow(expect.objectContaining({ code: "not_found" }))
  })
})
