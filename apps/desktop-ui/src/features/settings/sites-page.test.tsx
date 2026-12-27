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
  return { id, name, latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: null, obstructionFloorDeg: 0, bortleClass: null, sqmOverride: null, effectiveSqm: 20, sqmSource: "assumed" as const, timeZone: "Europe/Amsterdam", revision: 1, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
}

/** The settings host, plus `planning_remove_site` as the library answers it: `sites` are in the library's name order, and the default moves to the first remaining one. */
function serve(sites: ObservingSite[], defaultSiteId: string | null) {
  const state = catalog({ sites, defaultSiteId, settingsRevision: 3 })
  const host = settingsHost(state)
  mockIPC((command, args) => {
    if (command === "planning_save_site") {
      host.calls.push({ command, args: args as Record<string, unknown> })
      const { siteId, site: input } = args as { siteId: string | null; site: Partial<ObservingSite> & { name: string } }
      const saved = { ...site(siteId ?? "new", input.name), ...input, obstructionFloorDeg: input.obstructionFloorDeg ?? 0 } as ObservingSite
      state.sites = [...state.sites.filter((s) => s.id !== saved.id), saved]
      return { site: saved, needsReconfirmation: [] }
    }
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
  vi.useRealTimers()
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
    "says there is no default site when sites exist and none is the default, and drops the notice once one is (J15 S5a)",
    async () => {
      serve([site("z", "Test Zeta")], null)
      const user = renderAt("/settings/sites")
      expect(await screen.findByText(m.site_no_default())).toBeInTheDocument()
      expect(defaultRow()).toBeUndefined()
      const row = screen.getByRole("rowheader", { name: "Test Zeta" }).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /Test Zeta/ }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_make_default()}`) }))
      await user.click(await screen.findByRole("button", { name: m.settings_make_default() }))
      await waitFor(() => expect(defaultRow()).toBe("Test Zeta"))
      expect(screen.queryByText(m.site_no_default())).toBeNull()
    },
    TEST_MS,
  )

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
    "edits, validates, saves and reopens a site's obstruction floor",
    async () => {
      const host = serve([site("a", "Test Alpha")], "a")
      const user = renderAt("/settings/sites")
      const open = async () => {
        const row = (await screen.findByRole("rowheader", { name: "Test Alpha" })).closest("tr") as HTMLElement
        await user.click(within(row).getByRole("button", { name: /Test Alpha/ }))
        await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}`) }))
        const dialog = await screen.findByRole("dialog")
        return { dialog, floor: within(dialog).getByRole("spinbutton", { name: new RegExp(m.site_obstruction_floor_field().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) }) }
      }
      let { dialog, floor } = await open()
      expect(floor).toHaveValue(0)
      await user.clear(floor)
      await user.type(floor, "95")
      expect(await within(dialog).findByText(m.site_error_obstruction_floor())).toBeInTheDocument()
      expect(host.sent("planning_save_site")).toEqual([])
      await user.clear(floor)
      await user.type(floor, "15")
      await user.click(within(dialog).getByRole("button", { name: m.site_save_changes_button() }))
      await waitFor(() => expect(host.sent("planning_save_site")).toHaveLength(1))
      expect((host.sent("planning_save_site")[0] as { site: { obstructionFloorDeg: number } }).site.obstructionFloorDeg).toBe(15)
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      ;({ dialog, floor } = await open())
      expect(floor).toHaveValue(15)
    },
    TEST_MS,
  )

  it(
    "refuses an obstruction floor of 90 before save, because the site model needs it below 90",
    async () => {
      const host = serve([site("a", "Test Alpha")], "a")
      const user = renderAt("/settings/sites")
      const row = (await screen.findByRole("rowheader", { name: "Test Alpha" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /Test Alpha/ }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      const floor = within(dialog).getByRole("spinbutton", { name: new RegExp(m.site_obstruction_floor_field().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) })
      await user.clear(floor)
      await user.type(floor, "90")
      await user.click(within(dialog).getByRole("button", { name: m.site_save_changes_button() }))
      expect(await within(dialog).findByText(m.site_error_obstruction_floor())).toBeInTheDocument()
      expect(host.sent("planning_save_site")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "refuses a name another site already has, and names that site",
    async () => {
      const host = serve([site("a", "Test Alpha")], "a")
      const user = renderAt("/settings/sites")
      await screen.findByRole("rowheader", { name: "Test Alpha" })
      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.tonight_add_site()}`) }))
      const dialog = await screen.findByRole("dialog")
      await user.type(within(dialog).getByRole("textbox", { name: new RegExp(m.site_name()) }), "Test Alpha")
      await user.click(within(dialog).getByRole("button", { name: m.tonight_add_site() }))
      expect(await within(dialog).findByText(m.site_error_name_taken({ name: "Test Alpha" }))).toBeInTheDocument()
      expect(host.sent("planning_save_site")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "keeps Add available with no name or coordinates: it focuses the Name field first and saves nothing (FR-046)",
    async () => {
      const host = serve([site("a", "Test Alpha")], "a")
      const user = renderAt("/settings/sites")
      await screen.findByRole("rowheader", { name: "Test Alpha" })
      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.tonight_add_site()}`) }))
      const dialog = await screen.findByRole("dialog")
      const add = within(dialog).getByRole("button", { name: m.tonight_add_site() })
      expect(add).not.toHaveAttribute("aria-disabled", "true")
      await user.click(add)
      const name = within(dialog).getByRole("textbox", { name: new RegExp(m.site_name()) })
      expect(name).toHaveFocus()
      expect(name).toBeInvalid()
      expect(within(dialog).getByRole("spinbutton", { name: new RegExp(m.site_latitude_field().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) })).toBeInvalid()
      expect(host.sent("planning_save_site")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "pre-fills a new site's zone from the computer's zone when the longitude is near it, and saves it",
    async () => {
      vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({ timeZone: "Europe/Amsterdam" } as Intl.ResolvedDateTimeFormatOptions)
      const host = serve([], null)
      const user = renderAt("/settings/sites")
      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.tonight_add_site()}`) }))
      const dialog = await screen.findByRole("dialog")
      const zone = within(dialog).getByRole("combobox", { name: new RegExp(m.site_time_zone()) })
      expect(zone).toHaveValue("")
      const field = (label: string) => within(dialog).getByRole("spinbutton", { name: new RegExp(label.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) })
      await user.type(field(m.site_latitude_field()), "52.1")
      await user.type(field(m.site_longitude_field()), "5.1")
      await waitFor(() => expect(zone).toHaveValue("Europe/Amsterdam"))
      await user.type(within(dialog).getByRole("textbox", { name: new RegExp(m.site_name()) }), "Test Home")
      await user.click(within(dialog).getByRole("button", { name: m.tonight_add_site() }))
      await waitFor(() => expect(host.sent("planning_save_site")).toHaveLength(1))
      expect((host.sent("planning_save_site")[0] as { site: { timeZone: string } }).site.timeZone).toBe("Europe/Amsterdam")
    },
    TEST_MS,
  )

  it(
    "clears a zone the app pre-filled when the longitude moves out of range, in any season",
    async () => {
      vi.useFakeTimers({ toFake: ["Date"] })
      vi.setSystemTime(new Date("2026-07-01T12:00:00Z"))
      vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({ timeZone: "Europe/Amsterdam" } as Intl.ResolvedDateTimeFormatOptions)
      serve([], null)
      const user = renderAt("/settings/sites")
      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.tonight_add_site()}`) }))
      const dialog = await screen.findByRole("dialog")
      const zone = within(dialog).getByRole("combobox", { name: new RegExp(m.site_time_zone()) })
      const longitude = within(dialog).getByRole("spinbutton", { name: new RegExp(m.site_longitude_field().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) })
      await user.type(longitude, "4.9")
      await waitFor(() => expect(zone).toHaveValue("Europe/Amsterdam"))
      await user.clear(longitude)
      await user.type(longitude, "-155")
      await waitFor(() => expect(zone).toHaveValue(""))
    },
    TEST_MS,
  )

  it(
    "keeps a zone the user chose when the longitude moves out of range",
    async () => {
      vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({ timeZone: "Europe/Amsterdam" } as Intl.ResolvedDateTimeFormatOptions)
      serve([], null)
      const user = renderAt("/settings/sites")
      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.tonight_add_site()}`) }))
      const dialog = await screen.findByRole("dialog")
      const zone = within(dialog).getByRole("combobox", { name: new RegExp(m.site_time_zone()) })
      const longitude = within(dialog).getByRole("spinbutton", { name: new RegExp(m.site_longitude_field().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")) })
      await user.type(longitude, "5.1")
      await waitFor(() => expect(zone).toHaveValue("Europe/Amsterdam"))
      await user.click(zone)
      await user.clear(zone)
      await user.type(zone, "Europe/Amsterdam")
      await user.click(await screen.findByRole("option", { name: "Europe/Amsterdam" }))
      await user.clear(longitude)
      await user.type(longitude, "-155")
      expect(zone).toHaveValue("Europe/Amsterdam")
    },
    TEST_MS,
  )

  it(
    "keeps the zone empty for a site far from the computer's zone, and says when a saved site has none",
    async () => {
      vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({ timeZone: "Europe/Amsterdam" } as Intl.ResolvedDateTimeFormatOptions)
      const host = serve([{ ...site("u", "Test Unset"), timeZone: "" }], "u")
      const user = renderAt("/settings/sites")
      const row = (await screen.findByRole("rowheader", { name: "Test Unset" })).closest("tr") as HTMLElement
      expect(within(row).getByText(m.site_time_zone_unset())).toBeInTheDocument()
      await user.click(within(row).getByRole("button", { name: /Test Unset/ }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      expect(within(dialog).getByText(m.site_time_zone_unset())).toBeInTheDocument()
      expect(within(dialog).getByRole("combobox", { name: new RegExp(m.site_time_zone()) })).toHaveValue("")
      await user.click(within(dialog).getByRole("button", { name: m.site_save_changes_button() }))
      expect(await screen.findByText(m.site_error_time_zone_empty())).toBeInTheDocument()
      expect(host.sent("planning_save_site")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "saves a site's Bortle class and typed SQM measurement through the dialog",
    async () => {
      const host = serve([{ ...site("a", "Test Alpha"), bortleClass: 4 }], "a")
      const user = renderAt("/settings/sites")
      const row = (await screen.findByRole("rowheader", { name: "Test Alpha" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /Test Alpha/ }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      await user.type(within(dialog).getByRole("spinbutton", { name: m.site_sqm_override_field() }), "21")
      await user.click(within(dialog).getByRole("button", { name: m.site_save_changes_button() }))
      await waitFor(() => expect(host.sent("planning_save_site")).toHaveLength(1))
      expect((host.sent("planning_save_site")[0] as { site: { bortleClass: number; sqmOverride: number } }).site).toMatchObject({ bortleClass: 4, sqmOverride: 21 })
    },
    TEST_MS,
  )

  it(
    "round-trips a site's zone through an edit",
    async () => {
      const host = serve([site("a", "Test Alpha")], "a")
      const user = renderAt("/settings/sites")
      const row = (await screen.findByRole("rowheader", { name: "Test Alpha" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /Test Alpha/ }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      const zone = within(dialog).getByRole("combobox", { name: new RegExp(m.site_time_zone()) })
      expect(zone).toHaveValue("Europe/Amsterdam")
      await user.click(zone)
      await user.clear(zone)
      await user.type(zone, "Europe/Athens")
      await user.click(await screen.findByRole("option", { name: "Europe/Athens" }))
      await user.click(within(dialog).getByRole("button", { name: m.site_save_changes_button() }))
      await waitFor(() => expect(host.sent("planning_save_site")).toHaveLength(1))
      expect((host.sent("planning_save_site")[0] as { site: { timeZone: string } }).site.timeZone).toBe("Europe/Athens")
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
})
