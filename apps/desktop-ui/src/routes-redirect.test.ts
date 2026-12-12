import { createMemoryHistory } from "@tanstack/react-router"
import { describe, expect, it } from "vitest"
import { createAppRouter } from "@/routes"

/** FR-042: `/plan` and `/storage` are not pages; they land on Targets and Settings > Locations. */
describe("removed page paths", () => {
  it.each([
    ["/plan", "/targets"],
    ["/storage", "/settings/locations"],
  ])("%s redirects to %s", async (from, to) => {
    const router = createAppRouter(createMemoryHistory({ initialEntries: [from] }))
    await router.load()
    expect(router.state.location.pathname).toBe(to)
  })
})
