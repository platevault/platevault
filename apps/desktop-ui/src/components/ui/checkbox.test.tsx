import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { Checkbox } from "./checkbox"

describe("Checkbox", () => {
  it("shows a check when checked", () => {
    render(<Checkbox checked aria-label="Row" />)
    expect(screen.getByRole("checkbox", { name: "Row" })).toBeChecked()
    expect(document.querySelector("[data-slot=checkbox-check]")).not.toBeNull()
    expect(document.querySelector("[data-slot=checkbox-mixed]")).toBeNull()
  })

  it("shows a distinct dash, not the check, when mixed", () => {
    render(<Checkbox indeterminate aria-label="All" />)
    expect(screen.getByRole("checkbox", { name: "All" })).toHaveAttribute("aria-checked", "mixed")
    expect(document.querySelector("[data-slot=checkbox-mixed]")).not.toBeNull()
    expect(document.querySelector("[data-slot=checkbox-check]")).toBeNull()
  })

  it("shows no glyph when unchecked", () => {
    render(<Checkbox aria-label="Row" />)
    expect(document.querySelector("[data-slot=checkbox-check],[data-slot=checkbox-mixed]")).toBeNull()
  })
})
