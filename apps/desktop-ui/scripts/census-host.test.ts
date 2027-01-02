// @vitest-environment node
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

  it("answers the commands every production route sends without a miss", async () => {
    for (const command of ["calibration_processes", "plate_solve_status", "library_build_identity"]) {
      expect(await Promise.resolve(handle(command, {}))).not.toBeNull()
      expect(misses.has(command)).toBe(false)
    }
  })
})
