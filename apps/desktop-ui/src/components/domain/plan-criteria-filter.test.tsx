import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import type { CriteriaDraft } from "./plan-criteria"
import { CriteriaFilterBar } from "./plan-criteria-filter"

const values: CriteriaDraft = { minAltitudeDeg: 30, darkness: "astronomical", moon: "below_horizon", minSeparationDeg: null, minDurationMinutes: 60 }

describe("CriteriaFilterBar (Targets filter)", () => {
  it("words its field tips for a list filter, with no Home setting named", () => {
    render(<CriteriaFilterBar controls={null} label="Criteria" values={values} set={() => {}} invalid={() => false} active={false} matchLabel="" onClear={() => {}} />)
    const tips = [m.criteria_min_altitude_tip(), m.criteria_darkness_tip(), m.criteria_moon_tip(), m.criteria_min_duration_tip()]
    const names = screen.getAllByRole("note").map((note) => note.getAttribute("aria-label") ?? "")
    for (const tip of tips) {
      expect(tip).not.toMatch(/Home/)
      expect(names.some((name) => name.includes(tip))).toBe(true)
    }
  })
})
