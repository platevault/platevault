import { act, fireEvent, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it } from "vitest"
import type { PlanMoonAvoidance } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { WhyGuidance } from "./why-guidance"

const curve = { distanceDeg: 30, widthDays: 4 }
const curves = { L: curve, Ha: curve, OIII: curve, SII: curve, RGB: curve } as unknown as PlanMoonAvoidance
const card = () => screen.queryByLabelText(m.target_why_guidance(), { selector: "[data-slot=hover-card-content]" })

describe("WhyGuidance", () => {
  it("opens on a press alone, without hover or focus (touch)", async () => {
    render(<WhyGuidance m={m} bands={["L"] as never} curves={curves} />)
    fireEvent.click(screen.getByRole("button", { name: m.target_why_guidance() }))
    expect(await screen.findByLabelText(m.target_why_guidance(), { selector: "[data-slot=hover-card-content]" })).toBeTruthy()
  })

  it("reopens with Enter after Escape while focus stays on the trigger", async () => {
    const user = userEvent.setup()
    render(<WhyGuidance m={m} bands={["L"] as never} curves={curves} compact />)
    const trigger = screen.getByRole("button", { name: m.target_why_guidance() })
    act(() => trigger.focus())
    await screen.findByLabelText(m.target_why_guidance(), { selector: "[data-slot=hover-card-content]" })
    await user.keyboard("{Escape}")
    await act(async () => {})
    expect(card()).toBeNull()
    act(() => trigger.focus())
    await user.keyboard("{Enter}")
    expect(await screen.findByLabelText(m.target_why_guidance(), { selector: "[data-slot=hover-card-content]" })).toBeTruthy()
  })
})
