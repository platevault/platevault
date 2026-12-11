import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it, vi } from "vitest"
import type { HomeCriteria } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { PlanCriteriaDialog } from "./plan-criteria-dialog"

const record: HomeCriteria = { criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "below_horizon" }, minDurationMinutes: 30 }, revision: 3 }

describe("PlanCriteriaDialog (Home)", () => {
  it("offers no Moon choice and saves moon none, even over an older stored Moon rule", async () => {
    const save = vi.fn(async () => ({ ok: true as const, value: null }))
    render(<PlanCriteriaDialog record={record} open onOpenChange={() => {}} save={save as never} />)
    expect(screen.queryByText(m.criteria_moon())).toBeNull()
    expect(screen.queryByText(m.criteria_moon_below_horizon())).toBeNull()
    expect(screen.queryByText(m.criteria_moon_min_separation())).toBeNull()
    await userEvent.setup().click(screen.getByRole("button", { name: m.home_save_criteria() }))
    expect(save).toHaveBeenCalledWith({ minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "none" }, minDurationMinutes: 30 }, 3)
  })
})
