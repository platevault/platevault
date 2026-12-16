import { afterEach, describe, expect, it, vi } from "vitest"
import type { LibraryFailure } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { failureMessage, recordFailure } from "./run-result"

const failureWith = (code: string): LibraryFailure =>
  ({
    source: "library",
    command: "x",
    error: { code, retry: "none", successors: [] },
  }) as unknown as LibraryFailure

afterEach(() => vi.restoreAllMocks())

describe("failureMessage", () => {
  it("falls back to the generic message for an unknown code, and logs it", () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {})
    expect(failureMessage(m, failureWith("brand_new_code"))).toBe(m.action_failure_unknown())
    expect(log).toHaveBeenCalledWith(expect.stringContaining("brand_new_code"))
  })

  it("does not resolve inherited names such as toString", () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    expect(failureMessage(m, failureWith("toString"))).toBe(m.action_failure_unknown())
  })

  it("words a known code and logs it", () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {})
    expect(failureMessage(m, failureWith("not_found"))).toBe(m.action_failure_not_found())
    expect(log).toHaveBeenCalledWith(expect.stringContaining("not_found"))
  })
})

describe("recordFailure", () => {
  it("logs once per failure however often it is worded", () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {})
    const failure = failureWith("conflict")
    failureMessage(m, failure)
    failureMessage(m, failure)
    recordFailure(failure)
    recordFailure(failure)
    expect(log).toHaveBeenCalledTimes(1)
    expect(log).toHaveBeenCalledWith(expect.stringContaining("conflict"))
  })

  it("logs two separate failures with the same code twice", () => {
    const log = vi.spyOn(console, "error").mockImplementation(() => {})
    recordFailure(failureWith("conflict"))
    recordFailure(failureWith("conflict"))
    expect(log).toHaveBeenCalledTimes(2)
  })

  it("words a numeric code with the generic message", () => {
    expect(failureMessage(m, failureWith(42 as unknown as string))).toBe(m.action_failure_unknown())
  })
})
