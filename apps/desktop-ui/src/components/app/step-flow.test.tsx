import { render, screen } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import type { StepFlow } from "./contracts"
import { StepStrip, stepReached } from "./step-flow"

const FLOW: StepFlow = {
  steps: [
    { id: "cleanup", label: "Clean up", state: "finished" },
    { id: "trash", label: "Trash", state: "current" },
    { id: "archive", label: "Archive", state: "todo" },
  ],
  current: "trash",
  ordered: true,
  proceed: { id: "proceed", label: "Proceed", run: vi.fn() },
  next: null,
}

describe("StepStrip", () => {
  it("marks the step on screen with a fill at body size, not with a tab underline", () => {
    render(<StepStrip flow={FLOW} viewing="cleanup" onSelect={vi.fn()} />)
    const viewed = screen.getByText("Clean up").closest<HTMLElement>("[data-step]")!
    const other = screen.getByText("Archive").closest<HTMLElement>("[data-step]")!
    // Only the flow's current step carries aria-current; the viewed one shows by its fill.
    expect(viewed).not.toHaveAttribute("aria-current")
    expect(screen.getByText("Trash").closest("[data-step]")).toHaveAttribute("aria-current", "step")
    expect(viewed).toHaveClass("text-sm", "rounded-md", "bg-accent")
    expect(other).not.toHaveClass("bg-accent")
    for (const step of [viewed, other]) expect(step.className).not.toMatch(/(^|\s)border-b/)
  })

  it("draws an ordered flow as a sequence, with a hidden arrow between steps, not as a set of choices", () => {
    const { container, rerender } = render(<StepStrip flow={FLOW} />)
    const arrows = container.querySelectorAll("[data-step-next]")
    expect(arrows).toHaveLength(FLOW.steps.length - 1)
    for (const arrow of arrows) expect(arrow).toHaveAttribute("aria-hidden", "true")
    rerender(<StepStrip flow={{ ...FLOW, ordered: false }} />)
    expect(container.querySelectorAll("[data-step-next]")).toHaveLength(0)
  })
})

describe("stepReached", () => {
  it("reaches the current step and those before it, never a later one, even while the flow is read-only", () => {
    for (const flow of [FLOW, { ...FLOW, proceed: null }]) {
      expect(stepReached(flow, "cleanup")).toBe(true)
      expect(stepReached(flow, "trash")).toBe(true)
      expect(stepReached(flow, "archive")).toBe(false)
    }
    expect(stepReached({ ...FLOW, steps: FLOW.steps.map((s) => ({ ...s, state: "finished" as const })), proceed: null }, "archive")).toBe(true)
  })
})
