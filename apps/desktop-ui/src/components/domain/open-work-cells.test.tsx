import { renderHook } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { useMessages } from "@/app/preferences"
import { waitsText } from "./open-work-cells"

describe("waitsText", () => {
  it("names a calibration wait generically: the payload has a session id, not which master is missing", () => {
    const { result } = renderHook(() => useMessages())
    const text = waitsText(result.current, [{ kind: "suggestion_needs_calibration", sessionId: "dark-only-session" }])
    expect(text).toBe(result.current.home_wait_calibration())
    expect(text).toBe("Calibration needed")
    expect(text).not.toMatch(/flat/i)
  })

  it("shows a dash for no waits and each distinct wait once", () => {
    const { result } = renderHook(() => useMessages())
    expect(waitsText(result.current, [])).toBe("–")
    const cal = { kind: "suggestion_needs_calibration", sessionId: "a" } as const
    expect(waitsText(result.current, [cal, { ...cal, sessionId: "b" }])).toBe("Calibration needed")
  })
})
