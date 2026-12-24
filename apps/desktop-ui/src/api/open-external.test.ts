import { afterEach, describe, expect, it, vi } from "vitest"
import { openExternal } from "./open-external"

describe("openExternal", () => {
  afterEach(() => {
    vi.restoreAllMocks()
  })

  it("does not fall back to window.open outside the desktop shell", async () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null)
    await openExternal("https://platevault.github.io/platevault/")
    expect(open).not.toHaveBeenCalled()
  })
})
