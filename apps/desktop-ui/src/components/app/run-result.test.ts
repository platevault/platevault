// @vitest-environment node
import { afterEach, describe, expect, it, vi } from "vitest"
import { type ActionResult, LibraryError, type LibraryFailure } from "@/api/ipc"
import { libraryFailure } from "@/app/catalogue/fixtures/results"
import { m } from "@/lib/i18n"
import { conflictError, failureMessage, isConflict, isRefusal, readFailureMessage, readFailureText, recordFailure, type RunFailure } from "./run-result"

const failureWith = (code: string): LibraryFailure =>
  ({
    source: "library",
    command: "x",
    error: { code, retry: "none", successors: [] },
  }) as unknown as LibraryFailure

function failed(code: Parameters<typeof libraryFailure>[0]): RunFailure {
  const result = libraryFailure(code, "retry")
  if (result.ok) throw new Error("fixture must fail")
  return result.failure
}

afterEach(() => vi.restoreAllMocks())

describe("readFailureMessage", () => {
  it("words a failed read as a read problem, not a save problem", () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    const failure = failed("persistence_failure")
    expect(readFailureMessage(m, failure)).toBe("PlateVault couldn't read this from the library.")
    expect(failureMessage(m, failure)).toBe("PlateVault couldn't save the change.")
  })

  it("words every other code as failureMessage does", () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    expect(readFailureMessage(m, failed("not_found"))).toBe("The record is no longer in the library.")
  })
})

describe("failureMessage", () => {
  it("words a camera_conflict refusal as a camera conflict, whatever its code", () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    const failure = {
      source: "library",
      command: "confirmCalibration",
      error: { code: "invalid_input", retry: "none", successors: [], masterRefusal: { reason: "camera_conflict", master: "m", projects: [] } },
    } as unknown as LibraryFailure
    expect(failureMessage(m, failure)).toBe("Camera conflict")
  })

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

describe("isRefusal and isConflict", () => {
  const ipcFailure: ActionResult<never> = { ok: false, failure: { source: "ipc", command: "libraryUpdateLocation", detail: "down" } }

  it("name the library's own answer by code", () => {
    expect(isConflict(libraryFailure("conflict", "review"))).toBe(true)
    expect(isConflict(libraryFailure("not_found", "review"))).toBe(false)
    expect(isRefusal(libraryFailure("invalid_input", "retry"), "conflict", "invalid_input")).toBe(true)
  })

  it("never take a success or a transport failure for a refusal", () => {
    expect(isConflict({ ok: true, data: 1 })).toBe(false)
    expect(isConflict(ipcFailure)).toBe(false)
  })
})

describe("conflictError", () => {
  it("is a retry conflict with nothing else set, and takes overrides", () => {
    expect(conflictError()).toEqual({ code: "conflict", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] })
    expect(conflictError({ retry: "review", currentRevision: 4 })).toMatchObject({ code: "conflict", retry: "review", currentRevision: 4 })
  })
})

describe("readFailureText", () => {
  it("words a library failure from the catalogue", () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    const result = libraryFailure("persistence_failure", "retry")
    if (result.ok) throw new Error("fixture must fail")
    expect(readFailureText(m, new LibraryError(result.failure))).toBe(m.action_failure_read_persistence_failure())
  })

  it("falls back for any other error: the read message, or the one given", () => {
    expect(readFailureText(m, new Error("boom"))).toBe(m.home_read_failed())
    expect(readFailureText(m, "boom", m.action_failure_unreachable())).toBe(m.action_failure_unreachable())
  })
})
