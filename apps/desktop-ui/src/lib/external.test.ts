import { describe, expect, it } from "vitest"
import { NOMINATIM_SEARCH_URL, OSM_COPYRIGHT_URL, OSM_TILE_URL } from "./external"

/** The hosts the Privacy page and the installer notice name. */
const ALLOWED_HOSTS = ["tile.openstreetmap.org", "www.openstreetmap.org", "nominatim.openstreetmap.org"]

describe("external hosts", () => {
  it("are https URLs on the hosts the privacy notices name", () => {
    for (const url of [OSM_TILE_URL.replace("{z}/{x}/{y}", "0/0/0"), OSM_COPYRIGHT_URL, NOMINATIM_SEARCH_URL]) {
      const parsed = new URL(url)
      expect(parsed.protocol).toBe("https:")
      expect(ALLOWED_HOSTS).toContain(parsed.host)
    }
  })
})
