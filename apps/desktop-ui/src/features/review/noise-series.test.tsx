import "@/test/jsdom-render"
import { render, screen } from "@testing-library/react"
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest"
import type { ReviewFrame_Serialize } from "@/api/ipc"
import { type PlotSeries, SessionPlots } from "@/components/domain/session-plots"
import { m } from "@/lib/i18n"
import { reviewHost } from "./__fixtures__/review-host"
import { FRAME_METRICS, formatMetric, frameColumns, metricLabel, metricOf } from "./columns"

const original = globalThis.ResizeObserver
beforeAll(() => {
  ;(SVGElement.prototype as unknown as { getComputedTextLength: () => number }).getComputedTextLength = () => 20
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
})

/** A fixture frame that also carries a measured background noise of `noise` DN, or none. */
function withNoise(frame: ReviewFrame_Serialize, noise: number | null): ReviewFrame_Serialize {
  if (noise === null) return frame
  const value = { ...frame.state.values[0]!, metric: "background_noise" as const, label: "Noise", value: noise, units: "dn" as const }
  return { ...frame, state: { ...frame.state, values: [...frame.state.values, value] } }
}

describe("background noise series", () => {
  it("is one of the plotted and tabled metrics, with its own label", () => {
    expect(FRAME_METRICS).toContain("background_noise")
    expect(metricLabel(m, "background_noise")).toBe(m.measure_metric_noise())
    expect(metricLabel(m, "background_noise")).not.toBe(metricLabel(m, "background_median"))
    expect(frameColumns(m).some((c) => c.id === "background_noise")).toBe(true)
  })

  it("plots a measured frame and leaves a frame without noise as a gap", () => {
    const [a, b] = reviewHost().frames
    const frames = [withNoise(a!, 12), withNoise(b!, null)]
    const series: PlotSeries = {
      id: "background_noise",
      label: metricLabel(m, "background_noise"),
      points: frames.flatMap((f, index) => {
        const v = metricOf(f, "background_noise")
        return v ? [{ id: f.asset.id, index, value: v.value!, name: f.display.name, rejected: false }] : []
      }),
      format: (v) => formatMetric(m, v, "dn"),
      tick: (v) => formatMetric(m, v, "dn"),
    }
    const { container } = render(<SessionPlots count={2} activeId={null} selected={new Set()} onSelect={vi.fn()} series={[series]} threshold={{ seriesId: "background_noise", direction: "above", value: 20 }} />)
    expect(container.querySelectorAll("[data-plot='background_noise'] [data-point]")).toHaveLength(1)
    expect(container.querySelector("[data-plot-threshold]")).not.toBeNull()
    expect(screen.getByText(m.review_plot_coverage({ count: "1", total: "2" }))).toBeTruthy()
  })
})
