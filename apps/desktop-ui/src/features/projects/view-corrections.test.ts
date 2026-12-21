// @vitest-environment node
/**
 * The Apply report's corrected-values line (astro_plan-rsact): it counts the
 * values written to patched copies, and does not claim a tool consumed them.
 */
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"

describe("Apply report: corrected values line", () => {
  it("reads one corrected value for a single value", () => {
    expect(m.view_corrections_patched({ count: 1, n: "1" })).toBe("1 corrected value written to patched copies")
  })

  it("reads the count for several values", () => {
    expect(m.view_corrections_patched({ count: 3, n: "3" })).toBe("3 corrected values written to patched copies")
  })
})
