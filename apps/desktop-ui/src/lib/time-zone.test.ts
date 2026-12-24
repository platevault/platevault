// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { describe, expect, it } from "vitest"
import { offsetMinutes, suggestZone, zoneIds } from "./time-zone"

const WINTER = new Date("2026-12-23T12:00:00Z")

describe("time zones", () => {
  it("reads a zone's UTC offset, with its half hours and DST", () => {
    expect(offsetMinutes("Europe/Amsterdam", WINTER)).toBe(60)
    expect(offsetMinutes("Europe/Amsterdam", new Date("2026-07-01T12:00:00Z"))).toBe(120)
    expect(offsetMinutes("Asia/Kolkata", WINTER)).toBe(330)
    expect(offsetMinutes("America/New_York", WINTER)).toBe(-300)
    expect(offsetMinutes("UTC", WINTER)).toBe(0)
    expect(offsetMinutes("Mars/Olympus", WINTER)).toBeNull()
  })

  it("suggests the computer's zone only for a site within an hour of it", () => {
    expect(suggestZone(5.1, "Europe/Amsterdam", WINTER)).toBe("Europe/Amsterdam")
    expect(suggestZone(15, "Europe/Amsterdam", WINTER)).toBe("Europe/Amsterdam")
    expect(suggestZone(-70.4, "Europe/Amsterdam", WINTER)).toBeNull()
    expect(suggestZone(151.2, "Europe/Amsterdam", WINTER)).toBeNull()
    expect(suggestZone(null, "Europe/Amsterdam", WINTER)).toBeNull()
    expect(suggestZone(5.1, null, WINTER)).toBeNull()
  })

  it("compares the standard offset, so the answer does not depend on daylight saving", () => {
    const summer = new Date("2026-07-01T12:00:00Z")
    expect(suggestZone(4.9, "Europe/Amsterdam", summer)).toBe("Europe/Amsterdam")
    expect(suggestZone(4.9, "Europe/Amsterdam", WINTER)).toBe("Europe/Amsterdam")
    expect(suggestZone(151.2, "Australia/Sydney", summer)).toBe("Australia/Sydney")
    expect(suggestZone(151.2, "Australia/Sydney", WINTER)).toBe("Australia/Sydney")
  })

  it("lists the webview's zones including UTC", () => {
    const ids = zoneIds()
    expect(ids).toContain("UTC")
    expect(ids).toContain("Europe/Amsterdam")
  })
})
