import { afterEach, describe, expect, it, vi } from "vitest"
import type { LibraryFailure } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { failureMessage } from "./run-result"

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
