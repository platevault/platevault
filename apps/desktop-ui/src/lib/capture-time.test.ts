// @vitest-environment node
/**
 * Capture times with the viewer's zone named, at the three display sites: the
 * Review table time and the Inspector time (both `localCaptureTime`) and the
 * session picker Start column and facet (`startText`). An offsetless DATE-OBS
 * is UTC, as the FITS standard (v4.0, 9.1.1) and the core read it.
 */
// Pinned before the imports: a zone west of UTC, with a summer and a winter date.
process.env.TZ = "America/Los_Angeles"
import { describe, expect, it } from "vitest"
import { localCaptureTime, startText } from "./capture-time"

describe("localCaptureTime (Review table, Inspector)", () => {
  it.each([
    ["Z suffix", "2026-09-16T18:59:00Z", "11:59 GMT-7"],
    ["offsetless is UTC, not local", "2026-09-16T18:59:00", "11:59 GMT-7"],
    ["offset +02:00", "2026-09-16T20:59:00+02:00", "11:59 GMT-7"],
    ["winter (no DST)", "2026-01-16T18:59:00", "10:59 GMT-8"],
  ])("%s", (_name, raw, shown) => {
    expect(localCaptureTime(raw)).toBe(shown)
  })

  it.each([["garbage", "not a date"], ["null", null], ["undefined", undefined], ["empty", ""]])("%s reads –", (_name, raw) => {
    expect(localCaptureTime(raw)).toBe("–")
  })
})

describe("startText (session picker Start)", () => {
  it("names the zone on the date and time", () => {
    expect(startText("2026-09-16T18:59:00.000Z")).toBe("16 Sep 2026, 11:59 GMT-7")
    expect(startText("2026-01-16T18:59:00.000Z")).toBe("16 Jan 2026, 10:59 GMT-8")
  })

  it("reads – with no start", () => {
    expect(startText(null)).toBe("–")
  })
})
