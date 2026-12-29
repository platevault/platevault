import { render } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { type FieldTile, FieldMap } from "./field-map"

const tile = (over: Partial<FieldTile> = {}): FieldTile => ({ fwhmPx: 3, eccentricity: 0.3, fittedCount: 20, background: 800, ...over })
/** Nine zones; the centre is 3.00 px, the bottom right 3.90 px (x1.3) and the top left has two stars. */
const tiles: FieldTile[] = [tile({ fwhmPx: null, eccentricity: null, fittedCount: 2 }), tile(), tile(), tile(), tile(), tile(), tile(), tile(), tile({ fwhmPx: 3.9, eccentricity: 0.6, fittedCount: 11, background: 960 })]

function cells(metric: Parameters<typeof FieldMap>[0]["metric"], data = tiles) {
  const { container } = render(<FieldMap tiles={data} metric={metric} label="Light_0001.fits" />)
  return container.querySelectorAll<HTMLElement>("[data-field-cell]")
}

describe("FieldMap", () => {
  it("renders nine cells with the printed values", () => {
    const all = cells("fwhm")
    expect(all).toHaveLength(9)
    expect(all[4]!.textContent).toContain("3.00")
    expect(all[8]!.textContent).toContain("3.90")
  })

  it("marks a zone soft at a ratio of 1.2 or more to the centre, with its ratio, and no other", () => {
    const all = cells("fwhm")
    expect(all[8]!.hasAttribute("data-soft")).toBe(true)
    expect(all[8]!.textContent).toContain("1.30")
    expect(all[1]!.hasAttribute("data-soft")).toBe(false)
    expect(all[4]!.textContent).not.toContain("×")
  })

  it("does not mark a ratio just under 1.2", () => {
    const near = tiles.map((t, i) => (i === 8 ? tile({ fwhmPx: 3.59 }) : t))
    expect(cells("fwhm", near)[8]!.hasAttribute("data-soft")).toBe(false)
  })

  it("reads a dash for a zone with fewer than 3 stars, and keeps its background", () => {
    expect(cells("fwhm")[0]!.textContent).toContain("–")
    document.body.innerHTML = ""
    expect(cells("background")[0]!.textContent).toContain("800.0")
  })

  it("gives every cell a text equivalent of the value, not just colour", () => {
    const all = cells("fwhm")
    expect(all[8]!.getAttribute("aria-label")).toMatch(/3\.90.*soft.*1\.30/)
    expect(all[0]!.getAttribute("aria-label")).toMatch(/no value/)
  })

  it("prints the star count with no ratio", () => {
    const all = cells("stars")
    expect(all[8]!.textContent).toContain("11")
    expect(all[8]!.textContent).not.toContain("×")
  })
})
