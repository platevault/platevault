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
import { formatList } from "@/lib/format"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { setLocale } from "@/app/preferences"
import { catalog, location, refusal, settingsHost, WORKFLOW } from "./__fixtures__/settings-host"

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

describe("Settings › Observing sites › Make default", () => {
  async function makeDefault(user: ReturnType<typeof userEvent.setup>, name: string) {
    const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp(name) }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_make_default()}`) }))
  }
  const defaultRow = () => screen.queryAllByText(m.status_default_site()).map((p) => p.closest("tr")?.querySelector("th")?.textContent ?? "").find(Boolean)

  // The default decides which site the reminders follow, and an Undo that only sets the old default back leaves them
  // needing reconfirmation with their block reason gone (a reminder's state and schedule are the library's): it asks first.
  it(
    "asks first, naming the reminders' move, and sends nothing until confirmed or on cancel",
    async () => {
      const host = settingsHost(catalog({ sites: [site("a", "Test Alpha"), site("b", "Test Beta")], defaultSiteId: "a", settingsRevision: 3 }))
      mockIPC(host.handler)
      const user = renderAt("/settings/sites")
      await makeDefault(user, "Test Beta")
      const confirm = await screen.findByRole("alertdialog")
      expect(within(confirm).getByText(m.settings_joined({ first: m.settings_default_named({ name: "Test Beta" }), second: m.site_reminders_change({ from: "Test Alpha", to: "Test Beta" }) }))).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.verb_cancel() }))
      expect(host.sent("planning_set_default_site")).toEqual([])
      expect(defaultRow()).toBe("Test Alpha")

      await makeDefault(user, "Test Beta")
      await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.settings_make_default() }))
      await waitFor(() => expect(host.sent("planning_set_default_site")).toEqual([{ siteId: "b", expectedRevision: 3 }]))
      await waitFor(() => expect(defaultRow()).toBe("Test Beta"))
      expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull()
    },
    TEST_MS,
  )
})

/** `naming_*` as the library answers them: a save stores an override (the default stores none), Restore defaults deletes every one. */
function namingHost(rows: NamingTemplate[]) {
  const state = catalog({ naming: structuredClone(rows) })
  const racing: { after: (() => void) | null } = { after: null }
  const host = { ...settingsHost(state), racing }
  mockIPC((command, args) => {
    const a = (args ?? {}) as { frameType?: string; template?: string; expected?: string | null }
    if (command === "naming_save") {
      host.calls.push({ command, args: a })
      state.naming = state.naming.map((t) => (t.frameType === a.frameType ? { ...t, template: a.template ?? t.template, overridden: a.template !== t.defaultTemplate } : t))
      return state.naming.find((t) => t.frameType === a.frameType)
    }
    if (command === "naming_get" && racing.after) {
      // Another window saves right after this read answers, before the write that follows it.
      const answer = structuredClone(state.naming)
      const save = racing.after
      racing.after = null
      queueMicrotask(save)
      return answer
    }
    if (command === "naming_save_if") {
      host.calls.push({ command, args: a })
      const found = state.naming.find((t) => t.frameType === a.frameType)
      const stored = found?.overridden ? found.template : null
      // As the library answers: the stored override is checked inside the write.
      if (stored !== (a.expected ?? null)) throw refusal("conflict", "review")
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
  // Restore defaults deletes every override, and an Undo that saves each one back is not one transaction: another window's
  // override saved between the read and the Restore would be deleted and absent from it. It keeps its confirmation.
  it(
    "Restore defaults asks first, and sends nothing on cancel",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, OVERRIDDEN_FLAT])
      const user = renderAt("/settings/naming")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      const confirm = await screen.findByRole("alertdialog")
      expect(within(confirm).getByText(m.settings_restore_naming_title())).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.verb_cancel() }))
      expect(host.sent("naming_restore_defaults")).toEqual([])
      expect(host.state.naming.filter((t) => t.overridden)).toHaveLength(2)

      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.settings_restore_defaults() }))
      await waitFor(() => expect(host.sent("naming_restore_defaults")).toHaveLength(1))
      expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull()
    },
    TEST_MS,
  )

  async function useDefault(user: ReturnType<typeof userEvent.setup>) {
    const field = await screen.findByRole("textbox", { name: m.naming_type_lights() })
    let row: HTMLElement | null = field.parentElement
    while (row && within(row).queryAllByRole("button", { name: m.settings_use_default() }).length !== 1) row = row.parentElement
    await user.click(within(row as HTMLElement).getByRole("button", { name: m.settings_use_default() }))
  }

  it(
    "Use default runs at once, and Undo saves the template it replaced",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      await useDefault(user)
      expect(await screen.findByText(m.store_saved_naming_default({ type: m.naming_type_lights() }))).toBeInTheDocument()
      noDialog()
      // The write names the override it read just before it, and the library checks it in its own transaction.
      expect(host.sent("naming_save_if")).toEqual([{ frameType: "light", template: "{target}/{filter}", expected: "{target}/lights" }])

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("naming_save_if").at(-1)).toEqual({ frameType: "light", template: "{target}/lights", expected: null }))
      await waitFor(() => expect(host.state.naming.find((t) => t.frameType === "light")?.overridden).toBe(true))
    },
    TEST_MS,
  )

  it(
    "Use default refuses a page that shows a template another window has replaced, and offers no Undo",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      await screen.findByRole("textbox", { name: m.naming_type_lights() })
      // Another window saved its own template after this page read.
      host.state.naming = host.state.naming.map((t) => (t.frameType === "light" ? { ...t, template: "{target}/other", overridden: true } : t))
      await useDefault(user)
      await waitFor(() => expect(host.sent("naming_save_if")).toHaveLength(1))
      expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull()
      expect(host.state.naming.find((t) => t.frameType === "light")?.template).toBe("{target}/other")
    },
    TEST_MS,
  )

  it(
    "Undo of Use default refuses after a template was saved since, and writes nothing",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      await useDefault(user)
      await undoButton()
      // Another window saves its own template for the type after Use default.
      host.state.naming = host.state.naming.map((t) => (t.frameType === "light" ? { ...t, template: "{target}/other", overridden: true } : t))
      await user.click(await undoButton())
      await waitFor(() => expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull())
      expect(host.sent("naming_save_if")).toHaveLength(1)
      expect(host.state.naming.find((t) => t.frameType === "light")?.template).toBe("{target}/other")
    },
    TEST_MS,
  )

  it(
    "Undo of Use default cannot overwrite a template another window saves between its read and its write",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      await useDefault(user)
      await undoButton()
      // The save lands after Undo's read answers the default, before its write: only the library's own check can refuse it.
      host.racing.after = () => {
        host.state.naming = host.state.naming.map((t) => (t.frameType === "light" ? { ...t, template: "{target}/other", overridden: true } : t))
      }
      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("naming_save_if")).toHaveLength(2))
      expect(host.state.naming.find((t) => t.frameType === "light")?.template).toBe("{target}/other")
    },
    TEST_MS,
  )

  it(
    "Use default sends no Undo write once the notice has ended",
    async () => {
      const host = namingHost([OVERRIDDEN_LIGHT, FLAT])
      const user = renderAt("/settings/naming")
      await useDefault(user)
      await undoButton()
      await endUndoWindow()
      expect(host.sent("naming_save_if")).toHaveLength(1)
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
      await waitFor(() => expect(getPreferences()).toMatchObject({ theme: "platevault-light", singleKeyShortcuts: false, locale: DEFAULT_LOCALE }))
    },
    TEST_MS,
  )

  it(
    "Undo refuses when a language was chosen after Restore, and changes nothing",
    async () => {
      const user = renderAt("/settings/appearance")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      const undo = await undoButton()
      act(() => setLocale("pt-BR"))
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(getPreferences()).toMatchObject({ theme: DEFAULT_THEME, singleKeyShortcuts: true, locale: "pt-BR" })
    },
    TEST_MS,
  )

  it(
    "Undo refuses when a theme was chosen after Restore, and changes nothing",
    async () => {
      const user = renderAt("/settings/appearance")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      const undo = await undoButton()
      act(() => setTheme("system"))
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(getPreferences()).toMatchObject({ theme: "system", singleKeyShortcuts: true })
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
  /** `racing`: another window hid the value first, so this window's Not now changes nothing. */
  function serve({ hiddenAtStart = [], racing = false, failOn = null }: { hiddenAtStart?: RigHiddenFilter[]; racing?: boolean; failOn?: string | null } = {}) {
    const base = catalog()
    const host = settingsHost(base)
    const state = { hidden: hiddenAtStart }
    const unknown = (): RigFilterValues[] => base.rigs.map((r: Rig) => ({ equipmentId: r.equipment.id, rigName: r.equipment.name, values: ["Halpha", "OIII"].map((value) => ({ value, sessionIds: [SESSION] })) }))
    mockIPC((command, args) => {
      const a = (args ?? {}) as { equipmentId?: string; values?: string[]; hidden?: boolean; strict?: boolean }
      if (command === "rig_unknown_filters") return unknown()
      if (command === "rig_hidden_filters") return state.hidden
      if (command === "rig_filters_set_hidden") {
        host.calls.push({ command, args: a })
        const values = a.values ?? []
        // As the library answers: one transaction, so a refusal anywhere writes nothing.
        if (failOn && values.includes(failOn)) throw refusal("persistence_failure", "retry")
        // Another window hid the values first, so this Not now changes nothing.
        if (racing) state.hidden = values.map((value) => ({ equipmentId: a.equipmentId ?? "", value }))
        const isHidden = (value: string) => state.hidden.some((h) => h.equipmentId === a.equipmentId && h.value === value)
        const changes = values.filter((value) => isHidden(value) !== a.hidden)
        if (a.strict && changes.length < values.length) throw refusal("conflict", "review")
        const next = racing ? [] : changes
        state.hidden = state.hidden.filter((h) => !(h.equipmentId === a.equipmentId && next.includes(h.value)))
        if (a.hidden) state.hidden = [...state.hidden, ...next.map((value) => ({ equipmentId: a.equipmentId ?? "", value }))]
        return next
      }
      return host.handler(command, args)
    })
    return { ...host, hiddenNow: () => state.hidden.map((h) => h.value).sort(), hideElsewhere: (value: string) => (state.hidden = [...state.hidden, { equipmentId: "rig-1", value }]) }
  }
  const TITLE = () => m.equipment_unknown_filter({ value: "Halpha", count: 1, n: "1" })

  const RIG = "rig-1"
  const hide = (value: string, strict: boolean, on: boolean) => ({ equipmentId: RIG, values: [value], hidden: on, strict })
  const BOTH_HIDDEN: RigHiddenFilter[] = [
    { equipmentId: RIG, value: "Halpha" },
    { equipmentId: RIG, value: "OIII" },
  ]
  const showBoth = { equipmentId: RIG, values: ["Halpha", "OIII"], hidden: false, strict: false }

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
      expect(host.sent("rig_filters_set_hidden")).toEqual([hide("Halpha", false, true)])

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("rig_filters_set_hidden").at(-1)).toEqual(hide("Halpha", true, false)))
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
      expect(host.sent("rig_filters_set_hidden")).toHaveLength(1)
      expect(screen.queryByText(TITLE())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "offers no Undo for a Not now that changed nothing: the hiding another window made is not this action's to undo",
    async () => {
      const host = serve({ racing: true })
      const user = renderAt("/settings/equipment")
      const shown = (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement
      await user.click(within(shown).getByRole("button", { name: m.equipment_not_now() }))
      expect(await screen.findByText(m.equipment_hidden_notice({ value: "Halpha" }))).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull()
      expect(host.sent("rig_filters_set_hidden")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "Show brings every hidden value back in one write, and Undo hides every one of them again in one write",
    async () => {
      const host = serve({ hiddenAtStart: BOTH_HIDDEN })
      const user = renderAt("/settings/equipment")
      await user.click(await screen.findByRole("button", { name: m.equipment_show() }))
      expect(await screen.findByText(m.equipment_shown_notice({ value: formatList(["Halpha", "OIII"]) }))).toBeInTheDocument()
      noDialog()
      expect(host.sent("rig_filters_set_hidden")).toEqual([showBoth])
      expect(await screen.findByText(TITLE())).toBeInTheDocument()

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("rig_filters_set_hidden").at(-1)).toEqual({ equipmentId: RIG, values: ["Halpha", "OIII"], hidden: true, strict: true }))
      await waitFor(() => expect(screen.queryByText(TITLE())).toBeNull())
      expect(host.hiddenNow()).toEqual(["Halpha", "OIII"])
    },
    TEST_MS,
  )

  it(
    "Show that fails on the second value leaves both hidden and offers no Undo",
    async () => {
      const host = serve({ hiddenAtStart: BOTH_HIDDEN, failOn: "OIII" })
      const user = renderAt("/settings/equipment")
      await user.click(await screen.findByRole("button", { name: m.equipment_show() }))
      await waitFor(() => expect(host.sent("rig_filters_set_hidden")).toHaveLength(1))
      expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull()
      expect(host.hiddenNow()).toEqual(["Halpha", "OIII"])
    },
    TEST_MS,
  )

  it(
    "Undo of Show refuses when a value was hidden again since, and writes nothing",
    async () => {
      const host = serve({ hiddenAtStart: BOTH_HIDDEN })
      const user = renderAt("/settings/equipment")
      await user.click(await screen.findByRole("button", { name: m.equipment_show() }))
      const undo = await undoButton()
      host.hideElsewhere("Halpha")
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("rig_filters_set_hidden")).toEqual([showBoth])
      expect(host.hiddenNow()).toEqual(["Halpha"])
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
    "Undo refuses after another save to the workflow settings, and writes nothing",
    async () => {
      const host = serve()
      const user = renderAt("/settings/locations")
      await makeDefault(user)
      const undo = await undoButton()
      // Another window saved the workflow settings after Make default.
      host.state.workflow = { ...host.state.workflow, revision: host.state.workflow.revision + 1 }
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("archive_default_set")).toHaveLength(1)
      expect(host.state.workflow.settings.storage.defaultArchive).toBe("loc-2")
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
  // Opening setup has no Undo that returns to Help, so its confirmation stays (J01).
  it(
    "asks first, and opens first-run setup only once confirmed",
    async () => {
      mockIPC(settingsHost(catalog({ setup: "finished" })).handler)
      const user = renderAt("/settings/help")
      await user.click(await screen.findByRole("button", { name: named(m.about_restart_setup()) }))
      const confirm = await screen.findByRole("alertdialog")
      await user.click(within(confirm).getByRole("button", { name: m.verb_cancel() }))
      expect(screen.getByRole("button", { name: named(m.about_restart_setup()) })).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: named(m.about_restart_setup()) }))
      await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.about_restart_setup() }))
      await waitFor(() => expect(screen.queryByRole("button", { name: named(m.about_restart_setup()) })).toBeNull())
    },
    TEST_MS,
  )
})

describe("Settings › Applications › Default View mode (063 FR-029)", () => {
  it(
    "saves at once, and Undo saves the earlier mode at the revision the write returned",
    async () => {
      const host = settingsHost(catalog())
      mockIPC(host.handler)
      const user = renderAt("/settings/applications")
      const before = host.state.workflow.settings.viewMode
      const next = before === "symlinks" ? m.domain_mode_copy() : m.domain_mode_symlink()
      await user.click(await screen.findByRole("button", { name: next }))
      await waitFor(() => expect(host.sent("workflow_settings_save")).toHaveLength(1))
      noDialog()
      const revision = host.state.workflow.revision
      expect(host.state.workflow.settings.viewMode).not.toBe(before)

      await user.click(await undoButton())
      await waitFor(() => expect(host.sent("workflow_settings_save")).toHaveLength(2))
      expect(host.sent("workflow_settings_save")[1]).toMatchObject({ expectedRevision: revision, settings: { viewMode: before } })
      expect(host.state.workflow.settings.viewMode).toBe(before)
    },
    TEST_MS,
  )

  it(
    "Undo refuses after another save to the workflow settings, and writes nothing",
    async () => {
      const host = settingsHost(catalog())
      mockIPC(host.handler)
      const user = renderAt("/settings/applications")
      const next = host.state.workflow.settings.viewMode === "symlinks" ? m.domain_mode_copy() : m.domain_mode_symlink()
      await user.click(await screen.findByRole("button", { name: next }))
      await waitFor(() => expect(host.sent("workflow_settings_save")).toHaveLength(1))
      const undo = await undoButton()
      host.state.workflow = { ...host.state.workflow, revision: host.state.workflow.revision + 1 }
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("workflow_settings_save")).toHaveLength(1)
    },
    TEST_MS,
  )
})
