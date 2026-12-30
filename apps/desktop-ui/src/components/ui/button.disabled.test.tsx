/** A disabled button reads as disabled, not as an enabled button at reduced opacity (astro_plan-g2aeo e). */
import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { Button } from "./button"

describe("disabled Button", () => {
  it("swaps the fill and text for the muted style and never fades", () => {
    render(
      <Button disabled>Apply</Button>,
    )
    const cls = screen.getByRole("button", { name: "Apply" }).className
    expect(cls).toContain("disabled:bg-muted")
    expect(cls).toContain("disabled:text-muted-foreground")
    expect(cls).not.toContain("opacity-45")
  })

  it("does the same for a button kept focusable by data-disabled", () => {
    render(
      <Button focusableWhenDisabled disabled>
        Apply
      </Button>,
    )
    const cls = screen.getByRole("button", { name: "Apply" }).className
    expect(cls).toContain("data-disabled:bg-muted")
    expect(cls).toContain("data-disabled:text-muted-foreground")
  })
})
