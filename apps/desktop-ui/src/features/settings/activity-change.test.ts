// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// rc.4 F-4 and F-31: a settings edit reads as words, never as stored JSON.
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { describeChange } from "./activity-change"

const snapshot = (locations: object[], defaultArchive: string | null = null) => JSON.stringify({ locations, defaultArchive })

describe("describeChange", () => {
  it("names an added location instead of printing the JSON", () => {
    const text = describeChange(m, snapshot([]), snapshot([{ id: "l1", name: "Captures" }]))
    expect(text).toBe("Locations: Added: Captures")
    expect(text).not.toMatch(/[{}[\]"]/)
  })

  it("names removed and renamed rows and a changed plain part", () => {
    const before = snapshot([{ id: "a", name: "Old" }, { id: "b", name: "Gone" }])
    const after = snapshot([{ id: "a", name: "New" }], "a")
    expect(describeChange(m, before, after)).toBe("Locations: Removed: Gone; Changed: New; Default archive changed")
  })

  it("counts rows that have no name", () => {
    expect(describeChange(m, JSON.stringify({ cameras: [] }), JSON.stringify({ cameras: [{ id: "1" }, { id: "2" }] }))).toBe("Cameras: Added: 2 unnamed")
  })

  it("names an added application profile instead of printing the JSON list", () => {
    const after = JSON.stringify([{ id: "p1", name: "Siril", args: "[]", capability_evidence: '{"inputBehavior":"unknown"}' }])
    const text = describeChange(m, "[]", after)
    expect(text).toBe("Added: Siril")
    expect(text).not.toMatch(/[{}[\]"]/)
  })

  it("keeps a plain value as before → after", () => {
    expect(describeChange(m, '"old"', '"new"')).toBe('"old" → "new"')
  })
})
