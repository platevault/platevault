// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Activity's To date ends at the next local midnight, whatever the clocks do
// that day (astro_plan-wnaph r2 finding 2).
import { afterAll, beforeAll, describe, expect, it } from "vitest"
import { filterEntries } from "./activity-page"

const zone = process.env.TZ
beforeAll(() => {
  process.env.TZ = "America/New_York"
})
afterAll(() => {
  if (zone === undefined) delete process.env.TZ
  else process.env.TZ = zone
})

const entry = (id: string, startedAt: string) => ({ id, what: id, outcome: null, outcomeText: "", startedAt, finishedAt: null })

describe("filterEntries To date across a clock change", () => {
  it("ends To 8 March 2026 at the local midnight after it, the day clocks go forward", () => {
    // 03:59Z on 9 March is 22:59 EST on 8 March; 04:30Z is 00:30 EDT on 9 March.
    const rows = [entry("last", "2026-03-09T03:59:00Z"), entry("next", "2026-03-09T04:30:00Z")]
    expect(filterEntries(rows, "", "", "2026-03-08").map((e) => e.id)).toEqual(["last"])
  })

  it("ends To 1 November 2026 at the local midnight after it, the day clocks go back", () => {
    // 04:30Z on 2 November is 23:30 EST on 1 November; 05:00Z is midnight.
    const rows = [entry("late", "2026-11-02T04:30:00Z"), entry("next", "2026-11-02T05:00:00Z")]
    expect(filterEntries(rows, "", "", "2026-11-01").map((e) => e.id)).toEqual(["late"])
  })

  it("starts From on the local midnight of its day", () => {
    const rows = [entry("before", "2026-11-01T03:59:00Z"), entry("on", "2026-11-01T04:00:00Z")]
    expect(filterEntries(rows, "", "2026-11-01", "").map((e) => e.id)).toEqual(["on"])
  })
})
