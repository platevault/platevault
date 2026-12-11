import { fireEvent, render, screen } from "@testing-library/react"
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import { type PlotPoint, type PlotSeries, SessionPlots } from "./session-plots"

// The plot measures its room before it draws; jsdom has no layout.
const original = globalThis.ResizeObserver
const textLength = (SVGElement.prototype as { getComputedTextLength?: () => number }).getComputedTextLength
beforeAll(() => {
  ;(SVGElement.prototype as { getComputedTextLength?: () => number }).getComputedTextLength = () => 20
  globalThis.ResizeObserver = class {
    constructor(private readonly callback: ResizeObserverCallback) {}
    observe(target: Element) {
      this.callback([{ target, contentRect: { width: 400, height: 200 } } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver)
    }
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
  ;(SVGElement.prototype as { getComputedTextLength?: () => number }).getComputedTextLength = textLength
})

const point = (id: string, index: number, value: number): PlotPoint => ({ id, index, value, name: `Light_${id}.fits`, rejected: false })
const series = (points: PlotPoint[]): PlotSeries => ({ id: "fwhm", label: "FWHM", points, format: (v) => `${v.toFixed(2)} px`, tick: (v) => v.toFixed(1) })
const props = { count: 2, activeId: null, selected: new Set<string>(), onSelect: vi.fn() }

describe("SessionPlots hover", () => {
  it("shows the refreshed value for the hovered frame, and no caption once it is gone", () => {
    const { container, rerender } = render(<SessionPlots {...props} series={[series([point("a", 0, 3), point("b", 1, 4)])]} />)
    fireEvent.pointerEnter(container.querySelector('[data-point="a"]')!)
    expect(screen.getByText(m.review_plot_point({ name: "Light_a.fits", value: "3.00 px" }))).toBeTruthy()
    rerender(<SessionPlots {...props} series={[series([point("a", 0, 5), point("b", 1, 4)])]} />)
    expect(screen.getByText(m.review_plot_point({ name: "Light_a.fits", value: "5.00 px" }))).toBeTruthy()
    rerender(<SessionPlots {...props} series={[series([point("b", 0, 4)])]} />)
    expect(screen.queryByText(/Light_a/)).toBeNull()
  })
})

describe("SessionPlots threshold", () => {
  const second: PlotSeries = { ...series([point("a", 0, 0.4), point("b", 1, 0.5)]), id: "ecc", label: "Eccentricity" }
  it("offers Select by threshold on each measured plot and names the plot's metric", () => {
    const onThreshold = vi.fn()
    render(<SessionPlots {...props} onThreshold={onThreshold} series={[series([point("a", 0, 3)]), second]} />)
    fireEvent.click(screen.getByRole("button", { name: m.review_plot_threshold_label({ metric: "Eccentricity" }) }))
    expect(onThreshold).toHaveBeenCalledExactlyOnceWith("ecc")
  })

  it("offers nothing on a plot with no measured value, nor without a host to act on it", () => {
    const { rerender } = render(<SessionPlots {...props} onThreshold={vi.fn()} series={[series([point("a", 0, 3)]), { ...second, points: [] }]} />)
    expect(screen.queryByRole("button", { name: m.review_plot_threshold_label({ metric: "Eccentricity" }) })).toBeNull()
    rerender(<SessionPlots {...props} series={[series([point("a", 0, 3)])]} />)
    expect(screen.queryByRole("button")).toBeNull()
  })
})
