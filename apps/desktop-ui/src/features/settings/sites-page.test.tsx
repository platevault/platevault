// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Settings › Observing sites: removing sites (J15 S5c, S5d) and the site
// dialog's map, place search and Use my location (J15 S6).
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { ObservingSite } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

function site(id: string, name: string): ObservingSite {
  return { id, name, latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: null, obstructionFloorDeg: 0, timeZone: "Europe/Amsterdam", revision: 1, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
}

/** The settings host, plus `planning_remove_site` as the library answers it: `sites` are in the library's name order, and the default moves to the first remaining one. */
function serve(sites: ObservingSite[], defaultSiteId: string | null) {
  const state = catalog({ sites, defaultSiteId, settingsRevision: 3 })
  const host = settingsHost(state)
  mockIPC((command, args) => {
    if (command !== "planning_remove_site") return host.handler(command, args)
    host.calls.push({ command, args: args as Record<string, unknown> })
    const { siteId } = args as { siteId: string }
    state.sites = state.sites.filter((s) => s.id !== siteId)
    if (state.defaultSiteId === siteId) {
      state.defaultSiteId = state.sites[0]?.id ?? null
      state.settingsRevision += 1
    }
    return { siteId, settings: { defaultSiteId: state.defaultSiteId, revision: state.settingsRevision }, needsReconfirmation: [] }
  })
  return host
}

function renderAt(url: string) {
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={createQueryClient()} />)
  return userEvent.setup()
}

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
  localStorage.clear()
  cleanup()
  clearMocks()
})

async function openRemove(user: ReturnType<typeof userEvent.setup>, name: string) {
  const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
  await user.click(within(row).getByRole("button", { name: new RegExp(name) }))
  await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_remove()}`) }))
  return screen.findByRole("alertdialog")
}

function defaultRow(): string | undefined {
  const pill = screen.queryAllByText(m.status_default_site())
  return pill.map((p) => p.closest("tr")?.querySelector("th")?.textContent ?? "").find(Boolean)
}

describe("Settings › Observing sites", () => {
  it(
    "removes the default site after its confirmation and makes the first remaining site by name the default (J15 S5c, S5d)",
    async () => {
      const host = serve([site("a", "Test Alpha"), site("mu", "Test Mu"), site("z", "Test Zeta")], "z")
      const user = renderAt("/settings/sites")

      let confirm = await openRemove(user, "Test Zeta")
      expect(within(confirm).getByText(m.settings_remove_title({ name: "Test Zeta" }))).toBeInTheDocument()
      expect(within(confirm).getByText(m.settings_joined({ first: m.project_remove_named({ name: "Test Zeta" }), second: m.settings_default_named({ name: "Test Alpha" }) }))).toBeInTheDocument()
      expect(host.sent("planning_remove_site")).toEqual([])
      await user.click(within(confirm).getByRole("button", { name: m.site_remove_confirm() }))
      await waitFor(() => expect(screen.queryByRole("rowheader", { name: "Test Zeta" })).toBeNull())
      expect(host.sent("planning_remove_site")).toEqual([{ siteId: "z", expectedRevision: 1, expectedSettingsRevision: 3, expectedNextDefaultId: "a" }])
      await waitFor(() => expect(defaultRow()).toBe("Test Alpha"))

      confirm = await openRemove(user, "Test Mu")
      expect(within(confirm).getByText(m.project_remove_named({ name: "Test Mu" }))).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.site_remove_confirm() }))
      await waitFor(() => expect(screen.queryByRole("rowheader", { name: "Test Mu" })).toBeNull())
      expect(defaultRow()).toBe("Test Alpha")

      confirm = await openRemove(user, "Test Alpha")
      expect(within(confirm).getByText(m.settings_joined({ first: m.project_remove_named({ name: "Test Alpha" }), second: m.site_no_default() }))).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.site_remove_confirm() }))
      expect(await screen.findByText(m.site_none())).toBeInTheDocument()
    },
    TEST_MS,
  )

  // The library orders names by UTF-8 bytes (fullwidth Z, then the galaxy, then the grin); JavaScript's `<` orders UTF-16 units (galaxy, grin, fullwidth Z).
  it.each([
    { removed: "\uFF3A", next: "\u{1F30C}", nextId: "galaxy" },
    { removed: "\u{1F30C}", next: "\uFF3A", nextId: "fz" },
    { removed: "\u{1F600}", next: "\uFF3A", nextId: "fz" },
  ])(
    "removing the default $removed names and sends $next, the first remaining site in the library's order",
    async ({ removed, next, nextId }) => {
      const sites = [site("fz", "\uFF3A"), site("galaxy", "\u{1F30C}"), site("grin", "\u{1F600}")]
      const removedId = sites.find((s) => s.name === removed)?.id as string
      const host = serve(sites, removedId)
      const user = renderAt("/settings/sites")
      const confirm = await openRemove(user, removed)
      expect(within(confirm).getByText(m.settings_joined({ first: m.project_remove_named({ name: removed }), second: m.settings_default_named({ name: next }) }))).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.site_remove_confirm() }))
      await waitFor(() => expect(host.sent("planning_remove_site")).toEqual([{ siteId: removedId, expectedRevision: 1, expectedSettingsRevision: 3, expectedNextDefaultId: nextId }]))
    },
    TEST_MS,
  )

  it(
    "fills the coordinates from Use my location, names a denied permission, and shows Map unavailable offline (J15 S6)",
    async () => {
      serve([], null)
      vi.spyOn(navigator, "onLine", "get").mockReturnValue(false)
      const getCurrentPosition = vi.fn()
      Object.defineProperty(navigator, "geolocation", { configurable: true, value: { getCurrentPosition } })
      const user = renderAt("/settings/sites")
      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.tonight_add_site()}`) }))
      const dialog = await screen.findByRole("dialog")
      expect(within(dialog).getByText(m.picker_map_unavailable())).toBeInTheDocument()

      getCurrentPosition.mockImplementationOnce((ok: PositionCallback) => ok({ coords: { latitude: 37.98381, longitude: 23.72754, altitude: null } } as GeolocationPosition))
      await user.click(within(dialog).getByRole("button", { name: m.picker_locate() }))
      await waitFor(() => expect(within(dialog).getByRole("spinbutton", { name: new RegExp(m.site_latitude_field().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) })).toHaveValue(37.98381))

      getCurrentPosition.mockImplementationOnce((_ok: PositionCallback, fail: PositionErrorCallback) => fail({ code: 1, PERMISSION_DENIED: 1 } as GeolocationPositionError))
      await user.click(within(dialog).getByRole("button", { name: m.picker_locate() }))
      expect(await within(dialog).findByText(m.picker_locate_denied())).toBeInTheDocument()
      act(() => undefined)
    },
    TEST_MS,
  )

  it(
    "offers the planning policy tips on the summary rows before Edit opens",
    async () => {
      const criteria = { criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "none", minSeparationDeg: null }, minDurationMinutes: 60 }, revision: 1 }
      mockIPC(settingsHost(catalog({ sites: [site("a", "Test Alpha")], defaultSiteId: "a", criteria } as never)).handler)
      renderAt("/settings/sites")
      for (const tip of [m.plan_reminder_lead_tip(), m.criteria_min_altitude_tip(), m.criteria_darkness_tip(), m.criteria_moon_home_tip(), m.criteria_min_duration_tip()]) {
        await waitFor(() => expect(screen.getAllByRole("note").some((note) => note.getAttribute("aria-label")?.includes(tip))).toBe(true))
      }
      const names = screen.getAllByRole("note").map((note) => note.getAttribute("aria-label") ?? "")
      expect(names.some((name) => name.includes(m.criteria_moon_tip()))).toBe(false)
    },
    TEST_MS,
  )
})
