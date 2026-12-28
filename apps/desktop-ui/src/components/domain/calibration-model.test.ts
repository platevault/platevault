import { describe, expect, it } from "vitest"
import { KIND_NAME, NO_KIND_NAME, PIN_KINDS } from "./calibration-model"

describe("calibration kinds", () => {
  it("names exactly the kinds a session pins: no dark-flat kind", () => {
    expect(Object.keys(KIND_NAME).sort()).toEqual([...PIN_KINDS].sort())
    expect(Object.keys(NO_KIND_NAME).sort()).toEqual([...PIN_KINDS].sort())
  })
})
