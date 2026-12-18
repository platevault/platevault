/**
 * Spec 063 FR-029 in Settings: a reversible action runs at once, without a
 * confirmation, and its Undo notice restores the state it changed. Each action
 * below is checked three ways: it runs at once, Undo sends its inverse, and the
 * notice ends without one.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest"
import type { NamingTemplate, ObservingSite, Rig, RigFilterValues, RigHiddenFilter } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { getPreferences, setSingleKeyShortcuts, setTheme } from "@/app/preferences"
import { DEFAULT_THEME } from "@/app/themes"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { setLocale } from "@/app/preferences"
import { catalog, location, settingsHost, WORKFLOW } from "./__fixtures__/settings-host"

const TEST_MS = 30_000
/** Longer than the Undo toast stays up (components/ui/toast.tsx: 8 s). */
const UNDO_WINDOW_MS = 8_500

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
beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
})
afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  localStorage.clear()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

/** A button name with or without the "…" a confirmation adds. */
const named = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}…?$`)
const undoButton = () => screen.findByRole("button", { name: m.wrapup_undo() })
const noDialog = () => expect(screen.queryByRole("alertdialog")).toBeNull()

/** Lets the Undo notice run out; the button is gone and nothing was sent for it. */
async function endUndoWindow() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS)
  })
  await waitFor(() => expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull())
}

function site(id: string, name: string): ObservingSite {
  return { id, name, latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: null, obstructionFloorDeg: 0, timeZone: "Europe/Amsterdam", revision: 1, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
}

describe("Settings › Observing sites › Make default (063 FR-029)", () => {
  async function makeDefault(user: ReturnType<typeof userEvent.setup>, name: string) {
    const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp(name) }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_make_default()}`) }))
  }
  const defaultRow = () => screen.queryAllByText(m.status_default_site()).map((p) => p.closest("tr")?.querySelector("th")?.textContent ?? "").find(Boolean)

  it(
    "runs at once, and Undo makes the previous default the default again",
    async () => {
      const host = settingsHost(catalog({ sites: [site("a", "Test Alpha"), site("b", "Test Beta")], defaultSiteId: "a", settingsRevision: 3 }))
      mockIPC(host.handler)
      const user = renderAt("/settings/sites")
      await makeDefault(user, "Test Beta")
      expect(await screen.findByText(m.store_saved_default_site({ name: "Test Beta" }))).toBeInTheDocument()
      noDialog()
      expect(host.sent("planning_set_default_site")).toEqual([{ siteId: "b", expectedRevision: 3 }])
      await waitFor(() => expect(defaultRow()).toBe("Test Beta"))

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("planning_set_default_site").at(-1)).toEqual({ siteId: "a", expectedRevision: 4 }))
      await waitFor(() => expect(defaultRow()).toBe("Test Alpha"))
    },
    TEST_MS,
  )

  it(
    "Undo of the first default leaves no default",
    async () => {
      const host = settingsHost(catalog({ sites: [site("a", "Test Alpha")], defaultSiteId: null, settingsRevision: 3 }))
      mockIPC(host.handler)
      const user = renderAt("/settings/sites")
      await makeDefault(user, "Test Alpha")
      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("planning_set_default_site").at(-1)).toEqual({ siteId: null, expectedRevision: 4 }))
      await waitFor(() => expect(defaultRow()).toBeUndefined())
    },
    TEST_MS,
  )

  it(
    "sends nothing more once the Undo notice has ended",
    async () => {
      const host = settingsHost(catalog({ sites: [site("a", "Test Alpha"), site("b", "Test Beta")], defaultSiteId: "a", settingsRevision: 3 }))
      mockIPC(host.handler)
      const user = renderAt("/settings/sites")
      await makeDefault(user, "Test Beta")
      await undoButton()
      await endUndoWindow()
      expect(host.sent("planning_set_default_site")).toHaveLength(1)
    },
    TEST_MS,
  )
})

/** `naming_*` as the library answers them: a save stores an override (the default stores none), Restore defaults deletes every one. */
function namingHost(rows: NamingTemplate[]) {
  const state = catalog({ naming: structuredClone(rows) })
  const host = settingsHost(state)
  mockIPC((command, args) => {
    const a = (args ?? {}) as { frameType?: string; template?: string }
    if (command === "naming_save") {
      host.calls.push({ command, args: a })
      state.naming = state.naming.map((t) => (t.frameType === a.frameType ? { ...t, template: a.template ?? t.template, overridden: a.template !== t.defaultTemplate } : t))
      return state.naming.find((t) => t.frameType === a.frameType)
    }
    if (command === "naming_restore_defaults") {
      host.calls.push({ command, args: a })
      state.naming = state.naming.map((t) => ({ ...t, template: t.defaultTemplate, overridden: false }))
      return state.naming
    }
    return host.handler(command, args)
  })
  return host
}
const LIGHT: NamingTemplate = { frameType: "light", template: "{target}/{filter}", defaultTemplate: "{target}/{filter}", overridden: false }
const FLAT: NamingTemplate = { frameType: "flat", template: "flats/{filter}/{date}", defaultTemplate: "flats/{filter}/{date}", overridden: false }
const OVERRIDDEN_LIGHT: NamingTemplate = { ...LIGHT, template: "{target}/lights" , overridden: true }
const OVERRIDDEN_FLAT: NamingTemplate = { ...FLAT, template: "flats/{date}", overridden: true }

describe("Settings › Naming (063 FR-029)", () => {
  it(
    "Restore defaults runs at once, and Undo saves every override back",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, OVERRIDDEN_FLAT])
      const user = renderAt("/settings/naming")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      expect(await screen.findByText(m.naming_restored_notice())).toBeInTheDocument()
      noDialog()
      expect(host.sent("naming_restore_defaults")).toHaveLength(1)
      expect(host.state.naming.some((t) => t.overridden)).toBe(false)

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("naming_save")).toEqual([
        { frameType: "light", template: "{target}/lights" },
        { frameType: "flat", template: "flats/{date}" },
      ]))
      await waitFor(() => expect(host.state.naming.filter((t) => t.overridden).map((t) => t.frameType)).toEqual(["light", "flat"]))
    },
    TEST_MS,
  )

  it(
    "Restore defaults sends no Undo write once the notice has ended",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      await undoButton()
      await endUndoWindow()
      expect(host.sent("naming_save")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "Use default runs at once, and Undo saves the template it replaced",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      const field = await screen.findByRole("textbox", { name: m.naming_type_lights() })
      let row: HTMLElement | null = field.parentElement
      while (row && within(row).queryAllByRole("button", { name: m.settings_use_default() }).length !== 1) row = row.parentElement
      await user.click(within(row as HTMLElement).getByRole("button", { name: m.settings_use_default() }))
      expect(await screen.findByText(m.store_saved_naming_default({ type: m.naming_type_lights() }))).toBeInTheDocument()
      noDialog()
      expect(host.sent("naming_save")).toEqual([{ frameType: "light", template: "{target}/{filter}" }])

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("naming_save").at(-1)).toEqual({ frameType: "light", template: "{target}/lights" }))
      await waitFor(() => expect(host.state.naming.find((t) => t.frameType === "light")?.overridden).toBe(true))
    },
    TEST_MS,
  )

  it(
    "Use default sends no Undo write once the notice has ended",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      const field = await screen.findByRole("textbox", { name: m.naming_type_lights() })
      let row: HTMLElement | null = field.parentElement
      while (row && within(row).queryAllByRole("button", { name: m.settings_use_default() }).length !== 1) row = row.parentElement
      await user.click(within(row as HTMLElement).getByRole("button", { name: m.settings_use_default() }))
      await undoButton()
      await endUndoWindow()
      expect(host.sent("naming_save")).toHaveLength(1)
    },
    TEST_MS,
  )
})

describe("Settings › Appearance › Restore defaults (063 FR-029)", () => {
  const apply = () => {
    act(() => {
      setSingleKeyShortcuts(false)
      setTheme("platevault-light")
    })
  }
  beforeEach(() => {
    mockIPC(settingsHost().handler)
    apply()
  })
  afterEach(() => {
    act(() => {
      setSingleKeyShortcuts(true)
      setTheme(DEFAULT_THEME)
    })
  })

  it(
    "runs at once, and Undo puts the earlier theme and shortcut preference back",
    async () => {
      const user = renderAt("/settings/appearance")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      expect(await screen.findByText(m.appearance_restored_notice())).toBeInTheDocument()
      noDialog()
      expect(getPreferences()).toMatchObject({ theme: DEFAULT_THEME, singleKeyShortcuts: true })

      await user.click(await undoButton())
      await waitFor(() => expect(getPreferences()).toMatchObject({ theme: "platevault-light", singleKeyShortcuts: false }))
    },
    TEST_MS,
  )

  it(
    "keeps the defaults once the Undo notice has ended",
    async () => {
      const user = renderAt("/settings/appearance")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      await undoButton()
      await endUndoWindow()
      expect(getPreferences()).toMatchObject({ theme: DEFAULT_THEME, singleKeyShortcuts: true })
    },
    TEST_MS,
  )
})

describe("Settings › Equipment › Not now on an unknown filter (063 FR-029)", () => {
  const SESSION = "sess-halpha"
  function serve() {
    const base = catalog()
    const host = settingsHost(base)
    let hidden: RigHiddenFilter[] = []
    const unknown = (): RigFilterValues[] => base.rigs.map((r: Rig) => ({ equipmentId: r.equipment.id, rigName: r.equipment.name, values: [{ value: "Halpha", sessionIds: [SESSION] }] }))
    mockIPC((command, args) => {
      const a = (args ?? {}) as { equipmentId?: string; value?: string; hidden?: boolean }
      if (command === "rig_unknown_filters") return unknown()
      if (command === "rig_hidden_filters") return hidden
      if (command === "rig_filter_set_hidden") {
        host.calls.push({ command, args: a })
        hidden = hidden.filter((h) => !(h.equipmentId === a.equipmentId && h.value === a.value))
        if (a.hidden) hidden = [...hidden, { equipmentId: a.equipmentId ?? "", value: a.value ?? "" }]
        return null
      }
      return host.handler(command, args)
    })
    return host
  }
  const TITLE = () => m.equipment_unknown_filter({ value: "Halpha", count: 1, n: "1" })

  it(
    "hides the notice at once, and Undo shows it again",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const shown = (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement
      await user.click(within(shown).getByRole("button", { name: m.equipment_not_now() }))
      expect(await screen.findByText(m.equipment_hidden_notice({ value: "Halpha" }))).toBeInTheDocument()
      noDialog()
      await waitFor(() => expect(screen.queryByText(TITLE())).toBeNull())

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("rig_filter_set_hidden").at(-1)).toEqual({ equipmentId: "rig-1", value: "Halpha", hidden: false }))
      expect(await screen.findByText(TITLE())).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "stays hidden once the Undo notice has ended",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const shown = (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement
      await user.click(within(shown).getByRole("button", { name: m.equipment_not_now() }))
      await undoButton()
      await endUndoWindow()
      expect(host.sent("rig_filter_set_hidden")).toHaveLength(1)
      expect(screen.queryByText(TITLE())).toBeNull()
    },
    TEST_MS,
  )
})

describe("Settings › Locations › Make default archive (063 FR-029)", () => {
  function serve() {
    const base = structuredClone(WORKFLOW)
    const host = settingsHost(catalog({ locations: [location("loc-1", "Lights", "captures"), location("loc-2", "Cold", "captures")], workflow: { ...base, settings: { ...base.settings, storage: { lowSpacePercent: 10, defaultArchive: "loc-1" } } } }))
    mockIPC(host.handler)
    return host
  }
  async function makeDefault(user: ReturnType<typeof userEvent.setup>) {
    const row = (await screen.findByRole("rowheader", { name: "Cold" })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp("Cold") }))
    await user.click(await screen.findByRole("menuitem", { name: named(m.settings_make_default()) }))
  }

  it(
    "runs at once, and Undo makes the earlier Default archive the Default again",
    async () => {
      const host = serve()
      const user = renderAt("/settings/locations")
      await makeDefault(user)
      expect(await screen.findByText(m.store_saved_default_archive({ name: "Cold" }))).toBeInTheDocument()
      noDialog()
      await waitFor(() => expect(host.sent("archive_default_set")).toEqual([{ location: "loc-2", expectedRevision: 5 }]))

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("archive_default_set").at(-1)).toEqual({ location: "loc-1", expectedRevision: 6 }))
      await waitFor(() => expect(host.state.workflow.settings.storage.defaultArchive).toBe("loc-1"))
    },
    TEST_MS,
  )

  it(
    "sends nothing more once the Undo notice has ended",
    async () => {
      const host = serve()
      const user = renderAt("/settings/locations")
      await makeDefault(user)
      await undoButton()
      await endUndoWindow()
      expect(host.sent("archive_default_set")).toHaveLength(1)
    },
    TEST_MS,
  )
})

describe("Settings › Help › Restart setup", () => {
  it(
    "opens first-run setup at once, with no confirmation",
    async () => {
      mockIPC(settingsHost(catalog({ setup: "finished" })).handler)
      const user = renderAt("/settings/help")
      await user.click(await screen.findByRole("button", { name: named(m.about_restart_setup()) }))
      noDialog()
      await waitFor(() => expect(screen.queryByRole("button", { name: named(m.about_restart_setup()) })).toBeNull())
    },
    TEST_MS,
  )
})
