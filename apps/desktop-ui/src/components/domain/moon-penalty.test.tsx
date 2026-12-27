import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { MOON_PENALTY_THRESHOLDS } from "@/api/ipc"
import { formatMultiplier, type PenaltySample, penaltyOf, rampColour, summarise } from "./moon-penalty"
import { MoonMultiplier, MoonPenaltyLegend, MoonPenaltyStrip } from "./sky-lines"

const limits = { ...MOON_PENALTY_THRESHOLDS }
const sample = (multiplier: number, extra: Partial<PenaltySample> = {}): PenaltySample => ({ multiplier, hardStop: false, assumed: false, separationDeg: 52, altitudeDeg: 18, ...extra })
const night = { samples: [0, 1, 2, 3].map((i) => ({ ms: Date.UTC(2026, 9, 14, 22, i * 10) })), from: 0, to: 3 }

describe("summarise", () => {
  it("gives worst, best, median and the not-possible share", () => {
    const s = summarise([sample(1), sample(2), sample(4), sample(18, { hardStop: true })])
    expect(s).toEqual({ best: 1, worst: 18, median: 3, notPossibleShare: 0.25 })
  })
  it("is null for no samples", () => expect(summarise([])).toBeNull())
})

describe("rampColour", () => {
  it("is the low anchor at 1x, the mid anchor at the good stop, the high anchor at the failing stop", () => {
    expect(rampColour(1, limits)).toContain("var(--moon-ramp-mid) 0%")
    expect(rampColour(limits.good, limits)).toContain("var(--moon-ramp-mid) 100%")
    expect(rampColour(limits.failing, limits)).toContain("var(--moon-ramp-high) 100%")
    expect(rampColour(99, limits)).toContain("var(--moon-ramp-high) 100%")
  })
})

describe("formatMultiplier", () => {
  it("keeps one decimal below 10x", () => {
    expect(formatMultiplier(2.24)).toBe("2.2x")
    expect(formatMultiplier(18.4)).toBe("18x")
  })
})

describe("MoonPenaltyStrip", () => {
  const penalties = [sample(1), sample(2.2, { assumed: true }), sample(4), sample(18, { hardStop: true })]
  it("names worst, best, median and share in its accessible name, with the worst as text", () => {
    const { container } = render(<MoonPenaltyStrip night={night} penalties={penalties} darkness={null} limits={limits} timeZone="UTC" />)
    expect(screen.getByRole("img", { name: /worst 18x, best 1.0x, median 3.1x, not possible for 25% of the dark time/ })).toBeInTheDocument()
    expect(container.querySelector("[data-moon-multiplier]")).toHaveTextContent("Not possible 18x")
  })
  it("marks only the not-possible cell with a cross-hatch", () => {
    const { container } = render(<MoonPenaltyStrip night={night} penalties={penalties} darkness={null} limits={limits} timeZone="UTC" />)
    expect(container.querySelectorAll("[data-cross-hatch]")).toHaveLength(1)
  })
})

describe("MoonMultiplier and legend", () => {
  it("shows a plain multiplier as text and the limits from the registry", () => {
    const { container } = render(
      <>
        <MoonMultiplier penalty={{ multiplier: 1.8, hardStop: false }} limits={limits} />
        <MoonPenaltyLegend limits={limits} />
      </>,
    )
    expect(container.querySelector("[data-moon-multiplier]")).toHaveTextContent("1.8x")
    expect(container.querySelector("[data-moon-legend]")).toHaveTextContent("3x red")
    expect(container.querySelector("[data-moon-legend]")).toHaveTextContent("above 10x")
  })
})

describe("penaltyOf", () => {
  const wire = { nightStartUtc: "2026-10-14T18:00:00Z", nightEndUtc: "2026-10-15T06:00:00Z", samples: [sample(1), sample(2), sample(3)] }
  it("spaces the samples evenly from the night's start to its end", () => {
    const drawn = penaltyOf(wire)!
    expect(drawn.night.samples.map((s) => s.ms)).toEqual([Date.parse("2026-10-14T18:00:00Z"), Date.parse("2026-10-15T00:00:00Z"), Date.parse("2026-10-15T06:00:00Z")])
    expect([drawn.night.from, drawn.night.to]).toEqual([0, 2])
  })
  it("is null without a series or samples", () => {
    expect(penaltyOf(null)).toBeNull()
    expect(penaltyOf({ ...wire, samples: [] })).toBeNull()
  })
})
