import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { BreadcrumbLink } from "./breadcrumb"

describe("BreadcrumbLink", () => {
  it("is a 24 px target (WCAG 2.5.8)", () => {
    render(<BreadcrumbLink href="/sessions">Sessions</BreadcrumbLink>)
    const link = screen.getByRole("link", { name: "Sessions" })
    expect(link).toHaveClass("min-h-6")
    expect(link).toHaveClass("leading-6")
    expect(link).toHaveAttribute("href", "/sessions")
  })
})
