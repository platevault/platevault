import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { ClearableInput } from "./clearable-input"

describe("ClearableInput clear button (WCAG 2.5.8)", () => {
  it("is a 24px target", () => {
    render(<ClearableInput value="abc" onValueChange={() => {}} aria-label="Search" />)
    const button = screen.getByRole("button", { name: m.verb_clear() })
    expect(button.className).toContain("size-6")
    expect(button.className).not.toContain("size-5")
  })
})
