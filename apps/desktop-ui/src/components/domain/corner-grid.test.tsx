import { render } from "@testing-library/react"
import { afterAll, beforeAll, describe, expect, it } from "vitest"
import { CornerGrid, type RegionStar } from "./corner-grid"
import type { PlateImage } from "./plate"

// The grid sizes its tiles from the room it measures (1000 x 600 px); jsdom has no ResizeObserver.
const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    constructor(private readonly callback: ResizeObserverCallback) {}
    observe(target: Element) {
      this.callback([{ target, contentRect: { width: 1000, height: 600 } } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver)
    }
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})

const image: PlateImage = { width: 600, height: 600, render: () => ({}) as ImageData }
const star = (over: Partial<RegionStar>): RegionStar => ({ id: 1, x: 300, y: 300, state: "fitted", fwhmPx: 4, eccentricity: 0, angleDeg: 0, ...over })

/** The centre tile's overlay, with one star in it (the centre tile covers x, y 204..396 of the 600 px image). */
function overlayOf(s: RegionStar, overlay: { fwhm: boolean; eccentricity: boolean }) {
  const measure = () => ({ stars: [s], fwhmPx: s.fwhmPx, eccentricity: s.eccentricity })
  const { container } = render(<CornerGrid image={image} measure={measure} stretch="linear" overlay={overlay} label="Light_0001.fits" />)
  return container.querySelector("[data-corner='middle-centre']")!
}

const lengthOf = (line: Element) => Math.hypot(Number(line.getAttribute("x2")) - Number(line.getAttribute("x1")), Number(line.getAttribute("y2")) - Number(line.getAttribute("y1")))

describe("CornerGrid overlays", () => {
  it("draws the FWHM circle with a radius of half the FWHM, because the FWHM is a diameter", () => {
    const circle = overlayOf(star({ fwhmPx: 4 }), { fwhm: true, eccentricity: false }).querySelector("circle")!
    expect(circle.getAttribute("r")).toBe("2")
  })

  it("draws no whisker for a round star", () => {
    const tile = overlayOf(star({ eccentricity: 0.05, angleDeg: 37 }), { fwhm: false, eccentricity: true })
    expect(tile.querySelector("line")).toBeNull()
  })

  it("draws a longer whisker for a more elongated star, in proportion to the elongation 1 - minor / major", () => {
    const low = lengthOf(overlayOf(star({ eccentricity: 0.5 }), { fwhm: false, eccentricity: true }).querySelector("line")!)
    document.body.innerHTML = ""
    const high = lengthOf(overlayOf(star({ eccentricity: 0.9 }), { fwhm: false, eccentricity: true }).querySelector("line")!)
    expect(high).toBeGreaterThan(low)
    // eccentricity e = sqrt(1 - (minor / major)^2), so the elongation is 1 - sqrt(1 - e^2)
    const elongation = (e: number) => 1 - Math.sqrt(1 - e * e)
    expect((high - 3) / (low - 3)).toBeCloseTo(elongation(0.9) / elongation(0.5), 5)
  })
})
