import "@/test/jsdom-render"
import { render } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import type { ReviewFrame_Serialize } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { reviewHost, STARS } from "./__fixtures__/review-host"
import { frameColumns, isUndersampledFwhm } from "./columns"
import { starItems } from "./star-details"

/** A fixture frame whose built-in FWHM is `fwhm` px. */
function withFwhm(fwhm: number): ReviewFrame_Serialize {
  const base = reviewHost().frames[0]!
  return { ...base, state: { ...base.state, values: base.state.values.map((v) => (v.metric === "fwhm_median" ? { ...v, value: fwhm } : v)) } }
}

describe("undersampled FWHM label (PIX-FR-22, PIX-AC-29)", () => {
  it("labels 1.5 px and not 2.5 px, in the table, and keeps both numbers", () => {
    const cell = frameColumns(m).find((c) => c.id === "fwhm_median")!.cell
    const low = render(<>{cell(withFwhm(1.5))}</>).container.textContent
    const high = render(<>{cell(withFwhm(2.5))}</>).container.textContent
    expect(low).toContain("1.50 px")
    expect(low).toContain(m.review_fwhm_undersampled({ value: "1.50 px" }))
    expect(high).toContain("2.50 px")
    expect(high).not.toContain(m.review_fwhm_undersampled({ value: "2.50 px" }))
  })

  it("labels a star's FWHM under 2 px in the star details and keeps the number", () => {
    const fwhmRow = (fwhmPx: number) => starItems(m, { ...STARS[0]!, fwhmPx }).find((i) => i.label === m.fields_label_unit({ label: m.measure_metric_fwhm(), unit: "px" }))!.value
    expect(fwhmRow(1.5)).toBe(m.review_fwhm_undersampled({ value: "1.50" }))
    expect(fwhmRow(2.5)).toBe("2.50")
  })

  it("puts the threshold at 2 px: 2 is not undersampled", () => {
    expect(isUndersampledFwhm(1.99)).toBe(true)
    expect(isUndersampledFwhm(2)).toBe(false)
  })
})
