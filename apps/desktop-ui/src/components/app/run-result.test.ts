import { describe, expect, it } from "vitest"
import { libraryFailure } from "@/app/catalogue/fixtures/results"
import { m } from "@/lib/i18n"
import { failureMessage, readFailureMessage, type RunFailure } from "./run-result"

function failed(code: Parameters<typeof libraryFailure>[0]): RunFailure {
  const result = libraryFailure(code, "retry")
  if (result.ok) throw new Error("fixture must fail")
  return result.failure
}

describe("readFailureMessage", () => {
  it("words a failed read as a read problem, not a save problem", () => {
    const failure = failed("persistence_failure")
    expect(readFailureMessage(m, failure)).toBe("PlateVault couldn't read this from the library.")
    expect(failureMessage(m, failure)).toBe("PlateVault couldn't save the change.")
  })

  it("words every other code as failureMessage does", () => {
    expect(readFailureMessage(m, failed("not_found"))).toBe("The record is no longer in the library.")
  })
})
