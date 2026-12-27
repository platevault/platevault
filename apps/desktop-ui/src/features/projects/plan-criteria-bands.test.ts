import { describe, expect, it } from "vitest"
import { bandsFor } from "./plan-criteria-override"

describe("bandsFor", () => {
  it("shows only the bands the goals use", () => {
    expect(bandsFor(["L", "R", "G", "B"], () => false)).toEqual(["L", "R", "G", "B"])
  })
  it("keeps a band that has a Project override", () => {
    expect(bandsFor(["L"], (b) => b === "Ha")).toEqual(["L", "Ha"])
  })
  it("shows every band when no goal names one", () => {
    expect(bandsFor([], () => false)).toHaveLength(7)
  })
})
