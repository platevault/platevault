/**
 * Settings › Locations retired Results notice (LIB-FR-32, LIB-AC-48): one
 * notice per retired Results location, naming it and the masters not adopted,
 * pointing to Import masters, and gone for good once dismissed.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, settingsHost } from "./__fixtures__/settings-host"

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

function open(retiredNotices: { locationId: string; name: string; mastersNotAdopted: number }[]) {
  const calls: string[] = []
  const host = settingsHost(catalog({ retiredNotices }))
  mockIPC((command, args) => {
    calls.push(command)
    return host.handler(command, args)
  })
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/settings/locations"] }))} client={createQueryClient()} />)
  return calls
}

describe("Settings › Locations retired Results notice", () => {
  it("names the location and the 3 masters not adopted, and a dismissed notice stays gone", async () => {
    const calls = open([{ locationId: "loc-res", name: "Old Results", mastersNotAdopted: 3 }])
    await screen.findByText("Old Results was retired", undefined, SETTLE)
    expect(screen.getByText("3 masters not adopted from Old Results. No file was changed. Go to Import masters to bring them in.")).toBeTruthy()
    expect(screen.getByRole("button", { name: "Import masters" })).toBeTruthy()
    await userEvent.setup().click(screen.getByRole("button", { name: "Dismiss" }))
    await waitFor(() => expect(screen.queryByText("Old Results was retired")).toBeNull(), SETTLE)
    expect(calls).toContain("library_dismiss_retired_results_notice")
  })

  it("names only the location when no master was left behind", async () => {
    open([{ locationId: "loc-res", name: "Old Results", mastersNotAdopted: 0 }])
    await screen.findByText("PlateVault no longer has a Results location type. Old Results was retired and no file was changed.", undefined, SETTLE)
    expect(screen.queryByRole("button", { name: "Import masters" })).toBeNull()
  })

  it("shows no notice when none was recorded", async () => {
    open([])
    await screen.findByRole("heading", { name: "Locations" }, SETTLE)
    expect(screen.queryByRole("button", { name: "Dismiss" })).toBeNull()
  })
})
