/**
 * Settings › Locations footprint read (J18/J19; LIB-FR-21): when
 * `library_location_footprints` is refused the rows and their volume values
 * stay, the Frames and Footprint cells say "Not read" (not the volume's
 * "Unknown"), and a scoped error offers Retry for that read only.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { footprintsQuery } from "./queries"
import { catalog, location, refusal, settingsHost } from "./__fixtures__/settings-host"

const SETTLE = { timeout: 5_000 }
const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})
afterEach(() => {
  vi.restoreAllMocks()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

describe("Settings › Locations footprint read", () => {
  it(
    "a refused refresh after a successful read shows the error, marks Frames and Footprint Not read, and Retry restores them",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const host = settingsHost(catalog({ locations: [captures], footprints: [{ locationId: "loc-cap", frameCount: 12, footprintBytes: 2048 } as never] }))
      let refuse = false
      mockIPC((command, args) => {
        if (command === "library_location_footprints" && refuse) throw refusal("not_found")
        return host.handler(command, args)
      })
      const user = userEvent.setup()
      const client = createQueryClient()
      render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/settings/locations"] }))} client={client} />)
      const row = (await screen.findByRole("rowheader", { name: "Astro-T7 captures" }, SETTLE)).closest("tr") as HTMLElement
      await within(row).findByText("12", undefined, SETTLE)
      expect(screen.queryByText("Couldn't read frame counts and footprints.")).toBeNull()
      refuse = true
      await act(async () => {
        await client.refetchQueries({ queryKey: footprintsQuery().queryKey }).catch(() => {})
      })
      const alert = await screen.findByText("Couldn't read frame counts and footprints.", undefined, SETTLE)
      expect(within(row).getAllByText("Not read")).toHaveLength(2)
      expect(within(row).queryByText("12")).toBeNull()
      expect(within(row).queryByText("2.0 KB")).toBeNull()
      refuse = false
      await user.click(within(alert.closest("[role=alert]") as HTMLElement).getByRole("button", { name: "Retry" }))
      await waitFor(() => expect(screen.queryByText("Couldn't read frame counts and footprints.")).toBeNull(), SETTLE)
      expect(within(row).queryByText("Not read")).toBeNull()
      expect(within(row).getByText("12")).toBeTruthy()
    },
    30_000,
  )
})
