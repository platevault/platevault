import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { GradeBadges } from "@/components/domain/grade-badges"
import { m } from "@/lib/i18n"
import { RecommendationBadge } from "./parts"

describe("RecommendationBadge", () => {
  it("spaces its icon and sides exactly as a band badge does", () => {
    render(
      <>
        <RecommendationBadge recommendation="broadband_ok" />
        <GradeBadges grades={[{ band: "L", grade: "good" }]} />
      </>,
    )
    const recommendation = screen.getByText(m.targets_recommend_broadband()).parentElement!
    const band = screen.getByText("L").parentElement!
    for (const cls of ["gap-0.5", "px-1.5"]) {
      expect(band.className).toContain(cls)
      expect(recommendation.className).toContain(cls)
    }
  })
})
