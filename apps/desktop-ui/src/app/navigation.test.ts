import { describe, expect, it } from "vitest"
import { STATIC_DESTINATIONS } from "./navigation"

describe("palette destinations", () => {
  // LIB-AC-48: there is no Results location role, so a palette search for it must not lead to Locations.
  it("does not offer Settings > Locations for the dropped Results role", () => {
    const locations = STATIC_DESTINATIONS.find((d) => d.to === "/settings/locations")
    expect(locations?.keywords.split(/\s+/)).not.toContain("results")
  })
})
