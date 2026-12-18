import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it, vi } from "vitest"
import type { LibraryPlanCriteria } from "@/api/ipc"
import { VALUES } from "@/test/plan-criteria"
import { m } from "@/lib/i18n"
import { SEED_CRITERIA } from "./plan-criteria"
import { PlanCriteriaDialog } from "./plan-criteria-dialog"

const record: LibraryPlanCriteria = { criteria: { ...VALUES, minDurationMinutes: 30 }, revision: 3 }

describe("PlanCriteriaDialog (Home)", () => {
  it("offers no Moon choice and saves the library's own Moon curves with the edited fields", async () => {
    const save = vi.fn(async () => ({ ok: true as const, value: null }))
    render(<PlanCriteriaDialog record={record} open onOpenChange={() => {}} save={save as never} />)
    expect(screen.queryByText(m.criteria_moon())).toBeNull()
    expect(screen.queryByText(m.criteria_moon_below_horizon())).toBeNull()
    expect(screen.queryByText(m.criteria_moon_min_separation())).toBeNull()
    await userEvent.setup().click(screen.getByRole("button", { name: m.home_save_criteria() }))
    expect(save).toHaveBeenCalledWith(record.criteria, 3)
  })

  it("opens on the seed with the failing row's revision when no stored values decode, and saves over that revision", async () => {
    const save = vi.fn(async () => ({ ok: true as const, value: null }))
    render(<PlanCriteriaDialog record={{ criteria: SEED_CRITERIA, revision: 7 }} open onOpenChange={() => {}} save={save as never} />)
    expect(screen.getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })).toHaveValue(30)
    expect(screen.getByRole("spinbutton", { name: new RegExp(m.criteria_min_duration()) })).toHaveValue(60)
    await userEvent.setup().click(screen.getByRole("button", { name: m.home_save_criteria() }))
    expect(save).toHaveBeenCalledWith(SEED_CRITERIA, 7)
  })
})
