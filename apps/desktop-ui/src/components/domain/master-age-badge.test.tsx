import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { MasterAgeBadge } from "./master-age-badge"

describe("MasterAgeBadge", () => {
  it("renders the CAL-FR-15 wording with the age and the old status", () => {
    render(<MasterAgeBadge ageDays={91} />)
    expect(screen.getByText("Old · 91 d")).toHaveAttribute("data-status", "masterAge:old")
  })
})
