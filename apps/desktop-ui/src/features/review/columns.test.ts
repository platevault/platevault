// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
import { describe, expect, it } from "vitest"
import type { MetricValue } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { metricText } from "./columns"

const value = (metric: MetricValue["metric"], reason: string | null): MetricValue => ({
  metric,
  label: "Stars",
  value: 2000,
  units: "count",
  state: "measured",
  reason,
  source: { kind: "built_in", method: "platevault.stars", version: 1 },
})

describe("metricText", () => {
  it("reads a star count the detector capped as a floor", () => {
    expect(metricText(m, value("star_count", "stars_capped"))).toBe("2,000+")
  })
  it("reads a complete star count as a number", () => {
    expect(metricText(m, value("star_count", null))).toBe("2,000")
  })
  it("leaves other metrics alone", () => {
    expect(metricText(m, value("fitted_star_count", "stars_capped"))).toBe("2,000")
  })
})
