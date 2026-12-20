import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { ListDetail } from "./page"

describe("ListDetail", () => {
  it("keeps the list at 18rem from 1440 px and 12.5rem below, so Settings tables fit the 1280 px window", () => {
    render(<ListDetail list={<nav aria-label="Settings" />} detail={<p>Locations</p>} />)
    const grid = screen.getByRole("navigation", { name: "Settings" }).parentElement!.parentElement!
    expect(grid).toHaveClass("grid", "grid-cols-[18rem_minmax(0,1fr)]", "max-[90rem]:grid-cols-[12.5rem_minmax(0,1fr)]")
    expect(grid.className).not.toMatch(/(^|\s)(lg|xl|2xl):grid-cols-/)
  })
})
