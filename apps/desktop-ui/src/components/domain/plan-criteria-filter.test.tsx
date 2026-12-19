import { fireEvent, render, screen, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import type { MoonAvoidance } from "./moon-curve"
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

  it("shows each band's two Moon numbers in place of the flat Moon choice and reports an edit as its band, field and value", () => {
    const curve = { distanceDeg: 120, widthDays: 14 }
    const moon: MoonAvoidance = { L: curve, R: curve, G: curve, B: curve, Ha: { distanceDeg: 60, widthDays: 7 }, SII: curve, OIII: curve }
    const set = vi.fn()
    render(<CriteriaFilterBar controls={null} label="Criteria" values={values} set={() => {}} invalid={() => false} moon={{ label: m.criteria_moon(), values: moon, set, invalid: (band, field) => band === "SII" && field === "widthDays" }} active={false} matchLabel="" onClear={() => {}} />)
    expect(screen.queryByRole("combobox", { name: new RegExp(m.criteria_moon()) })).toBeNull()
    const group = screen.getByRole("group", { name: m.criteria_moon() })
    expect(within(group).getAllByRole("spinbutton")).toHaveLength(14)
    const ha = within(group).getByRole("spinbutton", { name: m.moon_limits_cell({ band: "Ha", field: m.tonight_curve_separation() }) })
    expect(ha).toHaveValue(60)
    expect(within(group).getByRole("spinbutton", { name: m.moon_limits_cell({ band: "SII", field: m.tonight_curve_width() }) })).toHaveAttribute("aria-invalid", "true")
    fireEvent.change(ha, { target: { value: "75" } })
    expect(set).toHaveBeenCalledWith("Ha", "distanceDeg", 75)
  })

  it("keeps the flat Moon choice when no band curves are given", () => {
    render(<CriteriaFilterBar controls={null} label="Criteria" values={values} set={() => {}} invalid={() => false} active={false} matchLabel="" onClear={() => {}} />)
    expect(screen.getByRole("combobox", { name: new RegExp(m.criteria_moon()) })).toBeInTheDocument()
  })
})
