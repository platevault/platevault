import "@/test/jsdom-render"
import { render, screen } from "@testing-library/react"
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest"
import type { MetricId, ReviewFrame_Serialize } from "@/api/ipc"
import { type PlotSeries, SessionPlots } from "@/components/domain/session-plots"
import { m } from "@/lib/i18n"
import { reviewHost } from "./__fixtures__/review-host"
import { FRAME_METRICS, formatMetric, frameColumns, metricLabel, metricOf, snrParts, snrReasonWord } from "./columns"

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

type Snr = { snr: number; sky: number; noise: number; signal: number } | { reason: string }

/** A fixture frame carrying the stored SNR parts, with the number valid or unavailable for a reason. */
function withSnr(frame: ReviewFrame_Serialize, snr: Snr): ReviewFrame_Serialize {
  const base = frame.state.values[0]!
  const make = (metric: MetricId, value: number | null, units: "dn" | "dimensionless", reason: string | null = null) => ({
    ...base,
    metric,
    label: metric,
    value,
    units,
    state: value === null ? ("unavailable" as const) : ("measured" as const),
    reason,
  })
  const parts = "reason" in snr ? { snr: 0.7, sky: 1790, noise: 117, signal: 84 } : snr
  const values = [
    "reason" in snr ? make("snr_mean_mrs", null, "dimensionless", snr.reason) : make("snr_mean_mrs", parts.snr, "dimensionless"),
    make("snr_sky", parts.sky, "dn"),
    make("snr_noise", parts.noise, "dn"),
    make("snr_signal", parts.signal, "dn"),
  ]
  return { ...frame, state: { ...frame.state, values: [...frame.state.values, ...values] } }
}

const valid = { snr: 0.72, sky: 1790, noise: 117, signal: 84 }

describe("whole-image SNR series (PIX-FR-20, PIX-AC-45)", () => {
  it("is a plotted and tabled metric with the SNR label", () => {
    expect(FRAME_METRICS).toContain("snr_mean_mrs")
    expect(metricLabel(m, "snr_mean_mrs")).toBe(m.measure_metric_snr())
    expect(frameColumns(m).some((c) => c.id === "snr_mean_mrs")).toBe(true)
  })

  it("plots a valid frame and leaves an invalid and an unmeasured frame as gaps", () => {
    const [a, b] = reviewHost().frames
    const frames = [withSnr(a!, valid), withSnr(b!, { reason: "snr_no_signal" }), a!]
    const series: PlotSeries = {
      id: "snr_mean_mrs",
      label: metricLabel(m, "snr_mean_mrs"),
      points: frames.flatMap((f, index) => {
        const v = metricOf(f, "snr_mean_mrs")
        return v ? [{ id: `${f.asset.id}-${index}`, index, value: v.value!, name: f.display.name, rejected: false }] : []
      }),
      format: (v) => formatMetric(m, v, "dimensionless"),
      tick: (v) => formatMetric(m, v, "dimensionless"),
    }
    const { container } = render(<SessionPlots count={3} activeId={null} selected={new Set()} onSelect={vi.fn()} series={[series]} />)
    expect(container.querySelectorAll("[data-plot='snr_mean_mrs'] [data-point]")).toHaveLength(1)
    expect(screen.getByText(m.review_plot_coverage({ count: "1", total: "3" }))).toBeTruthy()
  })

  it("shows the three parts beside a valid number", () => {
    const [a] = reviewHost().frames
    expect(snrParts(m, withSnr(a!, valid))).toBe(m.review_snr_parts({ signal: "84 ADU", sky: "1,790 ADU", noise: "117 ADU" }))
    expect(snrParts(m, a!)).toBeNull()
    const column = frameColumns(m).find((c) => c.id === "snr_mean_mrs")!
    const { container } = render(<>{column.cell(withSnr(a!, valid))}</>)
    expect(container.textContent).toContain("0.72")
    expect(container.querySelector("[data-snr-parts]")?.textContent?.trim()).toBe(m.review_snr_parts({ signal: "84 ADU", sky: "1,790 ADU", noise: "117 ADU" }))
  })

  it("greys an invalid frame with its reason and shows no number", () => {
    const [a] = reviewHost().frames
    const column = frameColumns(m).find((c) => c.id === "snr_mean_mrs")!
    for (const [code, word] of [
      ["snr_correlated_noise", m.review_snr_reason_correlated_noise()],
      ["snr_strong_gradient", m.review_snr_reason_strong_gradient()],
      ["snr_no_signal", m.review_snr_reason_no_signal()],
      ["snr_trail_or_bright_artefact", m.review_snr_reason_trail_or_bright_artefact()],
    ] as const) {
      expect(snrReasonWord(m, code)).toBe(word)
      const { container, unmount } = render(<>{column.cell(withSnr(a!, { reason: code }))}</>)
      expect(container.querySelector("[data-snr-invalid]")?.textContent).toBe(word)
      expect(container.textContent).not.toMatch(/\d/)
      unmount()
    }
  })
})
