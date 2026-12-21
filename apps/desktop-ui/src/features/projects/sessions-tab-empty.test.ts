// @vitest-environment node
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"

describe("sessions tab empty state", () => {
  it("states the fact without pointing at Suggestions", () => {
    expect(m.project_no_sessions()).toBe("No sessions yet")
  })
})
