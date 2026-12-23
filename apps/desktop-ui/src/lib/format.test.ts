// @vitest-environment node
// West of UTC: a date-only value read as midnight UTC falls on the day before here.
process.env.TZ = "America/Los_Angeles"
import { describe, expect, it } from "vitest"
import { EMPTY, formatDate, formatLocalDateTime, formatLocalTime, numberText, orEmpty } from "./format"

describe("orEmpty", () => {
  it("replaces only null and undefined; zero and the empty string are values", () => {
    expect(orEmpty(null)).toBe(EMPTY)
    expect(orEmpty(undefined)).toBe(EMPTY)
    expect(orEmpty(0, numberText)).toBe("0")
    expect(orEmpty(5)).toBe("5")
    expect(orEmpty("")).toBe("")
  })
})

describe("formatDate", () => {
  it("reads a date-only value as the calendar date it names, in a zone west of UTC", () => {
    expect(formatDate("2026-09-16")).toBe("16 Sep 2026")
  })

  it("reads an instant in the given zone", () => {
    expect(formatDate("2026-09-16T03:00:00Z", "America/Los_Angeles")).toBe("15 Sep 2026")
    expect(formatDate("2026-09-16T03:00:00Z", "UTC")).toBe("16 Sep 2026")
  })
})

describe("local time with its zone named", () => {
  it("names the viewer's zone on a time and on a date and time", () => {
    expect(formatLocalTime("2026-09-16T18:59:00Z")).toBe("11:59 GMT-7")
    expect(formatLocalDateTime("2026-09-16T18:59:00Z")).toBe("16 Sep 2026, 11:59 GMT-7")
  })
})
