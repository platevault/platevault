import { describe, expect, it } from "vitest"
import type { TargetsSearchResult } from "@/api/ipc"
import { rankResults } from "./subjects-field"

const result = (designation: string, matchedAlias: string | null = null) => ({ target: { designation }, matchedAlias }) as unknown as TargetsSearchResult
const names = (rs: TargetsSearchResult[]) => rs.map((r) => r.target.designation)

describe("rankResults", () => {
  it("puts the exact designation first, then shorter designations, keeping core's order on ties", () => {
    const ranked = rankResults([result("M 100"), result("M 12"), result("M 10"), result("M1"), result("M 11")], "m 1")
    expect(names(ranked)).toEqual(["M1", "M 12", "M 10", "M 11", "M 100"])
  })
  it("ranks a matched alias equal to the text as exact", () => {
    expect(names(rankResults([result("NGC 6705 PPM 175"), result("NGC 6705", "M 11")], "M11"))).toEqual(["NGC 6705", "NGC 6705 PPM 175"])
  })
})
