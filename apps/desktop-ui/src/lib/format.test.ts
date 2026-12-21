// @vitest-environment node
// West of UTC: a date-only value read as midnight UTC falls on the day before here.
process.env.TZ = "America/Los_Angeles"
import { describe, expect, it } from "vitest"
import { formatDate } from "./format"

describe("formatDate", () => {
  it("reads a date-only value as the calendar date it names, in a zone west of UTC", () => {
    expect(formatDate("2026-09-16")).toBe("16 Sep 2026")
  })

  it("reads an instant in the given zone", () => {
    expect(formatDate("2026-09-16T03:00:00Z", "America/Los_Angeles")).toBe("15 Sep 2026")
    expect(formatDate("2026-09-16T03:00:00Z", "UTC")).toBe("16 Sep 2026")
  })
})
