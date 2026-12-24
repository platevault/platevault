import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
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

describe("ThresholdDialog value", () => {
  it("keeps Select available with no value: it focuses the value field, says why and selects nothing (FR-046)", async () => {
    const onSelect = vi.fn()
    render(<ThresholdDialog open onOpenChange={vi.fn()} frames={[]} onSelect={onSelect} />)
    const select = screen.getByRole("button", { name: m.review_select_frames({ count: 0 }) })
    expect(select).not.toHaveAttribute("aria-disabled", "true")
    await userEvent.click(select)
    const value = screen.getByRole("spinbutton", { name: new RegExp(m.review_threshold_value()) })
    expect(value).toHaveFocus()
    expect(value).toBeInvalid()
    expect(value).toHaveAccessibleDescription(m.review_threshold_value_missing())
    expect(onSelect).not.toHaveBeenCalled()
  })
})
