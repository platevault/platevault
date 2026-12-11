import { render, screen } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import { metricLabel } from "./columns"
import { ThresholdDialog } from "./threshold-dialog"

describe("ThresholdDialog metric", () => {
  it("opens on the metric a plot named, and on FWHM otherwise", () => {
    const { rerender } = render(<ThresholdDialog open onOpenChange={vi.fn()} frames={[]} metric="eccentricity_median" onSelect={vi.fn()} />)
    expect(screen.getByRole("combobox", { name: m.review_threshold_metric() }).textContent).toContain(metricLabel(m, "eccentricity_median"))
    rerender(<ThresholdDialog open={false} onOpenChange={vi.fn()} frames={[]} onSelect={vi.fn()} />)
    rerender(<ThresholdDialog open onOpenChange={vi.fn()} frames={[]} onSelect={vi.fn()} />)
    expect(screen.getByRole("combobox", { name: m.review_threshold_metric() }).textContent).toContain(metricLabel(m, "fwhm_median"))
  })
})
