/**
 * Spec 063 FR-029 in Settings: a reversible action runs at once, without a
 * confirmation, and its Undo notice hands the backend the token its write
 * answered. The backend owns the before-image and the version check; these
 * tests run against a fake that keeps the same rule as the library
 * (`crates/persistence/library/src/undo.rs`), so they check what the page
 * sends and shows: the forward command at once, the token and nothing else on
 * Undo, a stale refusal shown with nothing written, no Undo for a write that
 * changed nothing, and one Undo for a double click. The backend matrix itself
 * is in the Rust tests.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest"
import type { AppearancePreferences, NamingTemplate, ObservingSite, Rig, RigFilterValues, RigHiddenFilter, UndoToken } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { getPreferences, setLocale, setSingleKeyShortcuts, setTheme } from "@/app/preferences"
import { DEFAULT_THEME } from "@/app/themes"
import { AppRoot } from "@/app/root"
import { formatList } from "@/lib/format"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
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

async function endUndoWindow() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS)
  })
  await waitFor(() => expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull())
}

const DEFAULT_PREFERENCES: AppearancePreferences = {
  theme: { mode: "fixed", theme: "platevault-dark" },
  systemThemes: { dark: "platevault-dark", light: "platevault-light" },
  language: "en-GB",
  singleKeyShortcuts: true,
  automaticUpdateChecks: true,
  releaseCandidates: false,
}

/**
 * The library's Undo rule over `settingsHost`: every write of an entity moves its version; an undoable write keeps
 * what it replaced under a token; `library_undo` restores it only while the entity is still at the token's version,
 * once. The page never sees the kept values.
 */
function undoHost(host: ReturnType<typeof settingsHost>) {
  const versions = new Map<string, number>()
  const kept = new Map<string, { entity: string; after: number; restore: () => void }>()
  let next = 0
  const bump = (entity: string) => {
    const v = (versions.get(entity) ?? 0) + 1
    versions.set(entity, v)
    return v
  }
  const issue = (entity: string, after: number, restore: () => void, store: UndoToken["store"] = "library"): UndoToken => {
    next += 1
    const id = `00000000-0000-4000-8000-${String(next).padStart(12, "0")}`
    kept.set(id, { entity, after, restore })
    return { id, store, entity, afterVersion: after }
  }
  const s = host.state
  const hidden: RigHiddenFilter[] = []
  const prefs = { value: structuredClone(DEFAULT_PREFERENCES) }
  const view = () => ({ preferences: structuredClone(prefs.value), fallbacks: [] })
  const record = (command: string, args: unknown) => host.calls.push({ command, args: (args ?? {}) as Record<string, unknown> })
  const handler = (command: string, args?: unknown): unknown => {
    const a = (args ?? {}) as Record<string, unknown>
    switch (command) {
      case "workflow_settings_save":
      case "archive_default_set": {
        const answer = host.handler(command, args)
        versions.set("workflow-settings", s.workflow.revision)
        return answer
      }
      case "workflow_settings_save_undoable": {
        record(command, args)
        const before = structuredClone(s.workflow.settings)
        host.handler("workflow_settings_save", args)
        const after = s.workflow.revision
        versions.set("workflow-settings", after)
        return issue("workflow-settings", after, () => {
          s.workflow = { settings: before, revision: s.workflow.revision + 1 }
        })
      }
      case "archive_default_make": {
        record(command, args)
        const before = structuredClone(s.workflow.settings)
        host.handler("archive_default_set", args)
        versions.set("workflow-settings", s.workflow.revision)
        return issue("workflow-settings", s.workflow.revision, () => {
          s.workflow = { settings: before, revision: s.workflow.revision + 1 }
        })
      }
      case "naming_save": {
        record(command, args)
        s.naming = s.naming.map((t) => (t.frameType === a.frameType ? { ...t, template: a.template as string, overridden: a.template !== t.defaultTemplate } : t))
        bump(`naming/${a.frameType as string}`)
        return s.naming.find((t) => t.frameType === a.frameType)
      }
      case "naming_use_default": {
        record(command, args)
        const before = s.naming.find((t) => t.frameType === a.frameType) as NamingTemplate
        if (!before.overridden) return null
        s.naming = s.naming.map((t) => (t.frameType === a.frameType ? { ...t, template: t.defaultTemplate, overridden: false } : t))
        const entity = `naming/${a.frameType as string}`
        return issue(entity, bump(entity), () => {
          s.naming = s.naming.map((t) => (t.frameType === before.frameType ? before : t))
        })
      }
      case "rig_hidden_filters":
        return hidden
      case "rig_filters_set_hidden": {
        record(command, args)
        const rig = a.equipmentId as string
        const before = structuredClone(hidden)
        let changed = false
        for (const value of a.values as string[]) {
          const at = hidden.findIndex((h) => h.equipmentId === rig && h.value === value)
          if (a.hidden && at < 0) (hidden.push({ equipmentId: rig, value }), (changed = true))
          if (!a.hidden && at >= 0) (hidden.splice(at, 1), (changed = true))
        }
        if (!changed) return null
        const entity = `rig-filters/${rig}`
        return issue(entity, bump(entity), () => {
          hidden.splice(0, hidden.length, ...before)
        })
      }
      case "library_preferences":
        return view()
      case "library_change_preference": {
        const change = a.change as { field: string } & Record<string, unknown>
        const key = { theme: "theme", systemThemes: "systemThemes", language: "language", singleKeyShortcuts: "singleKeyShortcuts" }[change.field] as keyof AppearancePreferences
        const value = change.field === "theme" ? change.choice : change.field === "systemThemes" ? change.themes : change.field === "language" ? change.language : change.enabled
        if (key) Object.assign(prefs.value, { [key]: value })
        bump("preferences")
        return view()
      }
      case "library_restore_default_preferences": {
        record(command, args)
        const before = structuredClone(prefs.value)
        prefs.value = structuredClone(DEFAULT_PREFERENCES)
        const undo = issue("preferences", bump("preferences"), () => (prefs.value = before), "preferences")
        return { view: view(), undo }
      }
      case "library_undo": {
        record(command, args)
        const token = a.token as UndoToken
        const entry = kept.get(token.id)
        kept.delete(token.id)
        // As the library answers: unknown, used or stale is a conflict, and nothing is written.
        if (!entry || (versions.get(entry.entity) ?? 0) !== entry.after) throw refusal("conflict", "review")
        entry.restore()
        bump(entry.entity)
        return token.store === "preferences" ? view() : null
      }
    }
    return host.handler(command, args)
  }
  mockIPC(handler)
  return { ...host, handler, hidden, prefs, setHidden: (rows: RigHiddenFilter[]) => hidden.splice(0, hidden.length, ...rows) }
}

/** The Undo requests sent: the token, and nothing else. */
const undone = (host: ReturnType<typeof undoHost>) => host.sent("library_undo")

function site(id: string, name: string): ObservingSite {
  return { id, name, latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: null, obstructionFloorDeg: 0, bortleClass: null, sqmOverride: null, effectiveSqm: 20, sqmSource: "assumed" as const, timeZone: "Europe/Amsterdam", revision: 1, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
}

describe("Settings › Observing sites › Make default", () => {
  async function makeDefault(user: ReturnType<typeof userEvent.setup>, name: string) {
    const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp(name) }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_make_default()}`) }))
  }
  const defaultRow = () => screen.queryAllByText(m.status_default_site()).map((p) => p.closest("tr")?.querySelector("th")?.textContent ?? "").find(Boolean)

  // The default decides which site the reminders follow; an Undo would leave them needing reconfirmation: it asks first.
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

const LIGHT: NamingTemplate = { frameType: "light", template: "{target}/{filter}", defaultTemplate: "{target}/{filter}", overridden: false }
const FLAT: NamingTemplate = { frameType: "flat", template: "flats/{filter}/{date}", defaultTemplate: "flats/{filter}/{date}", overridden: false }
const OVERRIDDEN_LIGHT: NamingTemplate = { ...LIGHT, template: "{target}/lights", overridden: true }
const OVERRIDDEN_FLAT: NamingTemplate = { ...FLAT, template: "flats/{date}", overridden: true }

describe("Settings › Naming (063 FR-029)", () => {
  // Restore defaults deletes every override and has no true Undo: it keeps its confirmation.
  it(
    "Restore defaults asks first, and sends nothing on cancel",
    async () => {
      const host = undoHost(settingsHost(catalog({ naming: [OVERRIDDEN_LIGHT, OVERRIDDEN_FLAT] })))
      const user = renderAt("/settings/naming")
      await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
      const confirm = await screen.findByRole("alertdialog")
      expect(within(confirm).getByText(m.settings_restore_naming_title())).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.verb_cancel() }))
      expect(host.sent("naming_restore_defaults")).toEqual([])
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
    "Use default runs at once, and Undo sends only the token, restoring the template the write replaced",
    async () => {
      const host = undoHost(settingsHost(catalog({ naming: [OVERRIDDEN_LIGHT, FLAT] })))
      const user = renderAt("/settings/naming")
      await useDefault(user)
      noDialog()
      await waitFor(() => expect(host.sent("naming_use_default")).toEqual([{ frameType: "light" }]))
      const undo = await undoButton()
      // A double click sends one Undo.
      await user.dblClick(undo)
      await waitFor(() => expect(undone(host)).toHaveLength(1))
      expect(Object.keys(undone(host)[0] as object)).toEqual(["token"])
      await waitFor(() => expect(host.state.naming.find((t) => t.frameType === "light")).toEqual(OVERRIDDEN_LIGHT))
    },
    TEST_MS,
  )

  it(
    "Undo after a later save of that template is refused, and the later template stays",
    async () => {
      const host = undoHost(settingsHost(catalog({ naming: [OVERRIDDEN_LIGHT, FLAT] })))
      const user = renderAt("/settings/naming")
      await useDefault(user)
      const undo = await undoButton()
      host.handler("naming_save", { frameType: "light", template: "{target}/later" })
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.state.naming.find((t) => t.frameType === "light")?.template).toBe("{target}/later")
    },
    TEST_MS,
  )
})

describe("Settings › Appearance › Restore defaults (063 FR-029)", () => {
  // The preferences store answers only inside the desktop shell.
  beforeEach(() => {
    ;(globalThis as { isTauri?: boolean }).isTauri = true
  })
  afterEach(() => {
    act(() => {
      setSingleKeyShortcuts(true)
      setTheme(DEFAULT_THEME)
    })
    delete (globalThis as { isTauri?: boolean }).isTauri
  })

  async function restore(host: ReturnType<typeof undoHost>) {
    act(() => {
      setSingleKeyShortcuts(false)
      setTheme("platevault-light")
    })
    await waitFor(() => expect(host.prefs.value).toMatchObject({ singleKeyShortcuts: false, theme: { mode: "fixed", theme: "platevault-light" } }))
    const user = renderAt("/settings/appearance")
    await user.click(await screen.findByRole("button", { name: named(m.settings_restore_defaults()) }))
    expect(await screen.findByText(m.appearance_restored_notice())).toBeInTheDocument()
    noDialog()
    expect(getPreferences()).toMatchObject({ theme: DEFAULT_THEME, singleKeyShortcuts: true })
    return user
  }

  it(
    "runs at once, and Undo puts back every preference the store replaced and shows them",
    async () => {
      const host = undoHost(settingsHost())
      const user = await restore(host)
      await user.click(await undoButton())
      await waitFor(() => expect(getPreferences()).toMatchObject({ theme: "platevault-light", singleKeyShortcuts: false, locale: DEFAULT_LOCALE }))
      expect(host.prefs.value).toMatchObject({ theme: { mode: "fixed", theme: "platevault-light" }, singleKeyShortcuts: false })
      expect(undone(host)).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "Undo after another window saved a preference is refused, and that window's choice stays",
    async () => {
      const host = undoHost(settingsHost())
      const user = await restore(host)
      const undo = await undoButton()
      // Window B saved System after this window restored the defaults.
      host.handler("library_change_preference", { change: { field: "theme", choice: { mode: "system" } } })
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.prefs.value.theme).toEqual({ mode: "system" })
    },
    TEST_MS,
  )

  it(
    "keeps the defaults once the Undo notice has ended",
    async () => {
      const host = undoHost(settingsHost())
      await restore(host)
      await undoButton()
      await endUndoWindow()
      expect(undone(host)).toEqual([])
      expect(getPreferences()).toMatchObject({ theme: DEFAULT_THEME, singleKeyShortcuts: true })
    },
    TEST_MS,
  )
})

describe("Settings › Equipment › Not now and Show (063 FR-029)", () => {
  const RIG = "rig-1"
  const SESSION = "sess-halpha"
  function serve() {
    const base = catalog()
    const host = undoHost(settingsHost(base))
    const unknown = (): RigFilterValues[] => base.rigs.map((r: Rig) => ({ equipmentId: r.equipment.id, rigName: r.equipment.name, values: ["Halpha", "OIII"].map((value) => ({ value, sessionIds: [SESSION] })) }))
    const inner = host.handler
    mockIPC((command, args) => (command === "rig_unknown_filters" ? unknown() : inner(command, args)))
    return host
  }
  const TITLE = () => m.equipment_unknown_filter({ value: "Halpha", count: 1, n: "1" })
  const notNow = async (user: ReturnType<typeof userEvent.setup>) => {
    const shown = (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement
    await user.click(within(shown).getByRole("button", { name: m.equipment_not_now() }))
  }

  it(
    "Not now hides at once, and Undo shows it again",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      await notNow(user)
      expect(await screen.findByText(m.equipment_hidden_notice({ value: "Halpha" }))).toBeInTheDocument()
      noDialog()
      expect(host.sent("rig_filters_set_hidden")).toEqual([{ equipmentId: RIG, values: ["Halpha"], hidden: true }])
      await user.click(await undoButton())
      await waitFor(() => expect(undone(host)).toHaveLength(1))
      expect(await screen.findByText(TITLE())).toBeInTheDocument()
      expect(host.hidden).toEqual([])
    },
    TEST_MS,
  )

  it(
    "an older Not now's Undo after a newer hide is refused, and the newer hide stays (r3 finding 3)",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      await notNow(user)
      const undo = await undoButton()
      // Window B showed Halpha and hid it again.
      host.handler("rig_filters_set_hidden", { equipmentId: RIG, values: ["Halpha"], hidden: false })
      host.handler("rig_filters_set_hidden", { equipmentId: RIG, values: ["Halpha"], hidden: true })
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.hidden).toEqual([{ equipmentId: RIG, value: "Halpha" }])
    },
    TEST_MS,
  )

  it(
    "Show brings the whole Hidden line back in one write, and Undo hides it again",
    async () => {
      const host = serve()
      host.setHidden([
        { equipmentId: RIG, value: "Halpha" },
        { equipmentId: RIG, value: "OIII" },
      ])
      const user = renderAt("/settings/equipment")
      await user.click(await screen.findByRole("button", { name: m.equipment_show() }))
      expect(await screen.findByText(m.equipment_shown_notice({ value: formatList(["Halpha", "OIII"]) }))).toBeInTheDocument()
      expect(host.sent("rig_filters_set_hidden")).toEqual([{ equipmentId: RIG, values: ["Halpha", "OIII"], hidden: false }])
      await user.click(await undoButton())
      await waitFor(() => expect(host.hidden.map((h) => h.value)).toEqual(["Halpha", "OIII"]))
    },
    TEST_MS,
  )
})

describe("Settings › Locations › Make default archive (063 FR-029)", () => {
  function serve() {
    const base = structuredClone(WORKFLOW)
    return undoHost(settingsHost(catalog({ locations: [location("loc-1", "Lights", "captures"), location("loc-2", "Cold", "captures")], workflow: { ...base, settings: { ...base.settings, storage: { lowSpacePercent: 10, defaultArchive: "loc-1" } } } })))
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
      await waitFor(() => expect(host.sent("archive_default_make")).toEqual([{ location: "loc-2", expectedRevision: 5 }]))
      await user.click(await undoButton())
      await waitFor(() => expect(host.state.workflow.settings.storage.defaultArchive).toBe("loc-1"))
    },
    TEST_MS,
  )

  it(
    "Undo after another save of the settings is refused, and writes nothing",
    async () => {
      const host = serve()
      const user = renderAt("/settings/locations")
      await makeDefault(user)
      const undo = await undoButton()
      host.handler("workflow_settings_save", { settings: host.state.workflow.settings, expectedRevision: host.state.workflow.revision })
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.state.workflow.settings.storage.defaultArchive).toBe("loc-2")
    },
    TEST_MS,
  )
})

describe("Settings › Applications › Default View mode (063 FR-029)", () => {
  it(
    "saves at once, and Undo puts the earlier mode back",
    async () => {
      const host = undoHost(settingsHost(catalog()))
      const user = renderAt("/settings/applications")
      const before = host.state.workflow.settings.viewMode
      const next = before === "symlinks" ? m.domain_mode_copy() : m.domain_mode_symlink()
      await user.click(await screen.findByRole("button", { name: next }))
      await waitFor(() => expect(host.sent("workflow_settings_save_undoable")).toHaveLength(1))
      noDialog()
      expect(host.state.workflow.settings.viewMode).not.toBe(before)
      await user.click(await undoButton())
      await waitFor(() => expect(host.state.workflow.settings.viewMode).toBe(before))
      expect(host.sent("workflow_settings_save_undoable")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "Undo after another save of the workflow settings is refused, and writes nothing",
    async () => {
      const host = undoHost(settingsHost(catalog()))
      const user = renderAt("/settings/applications")
      const before = host.state.workflow.settings.viewMode
      const next = before === "symlinks" ? m.domain_mode_copy() : m.domain_mode_symlink()
      await user.click(await screen.findByRole("button", { name: next }))
      const undo = await undoButton()
      host.handler("workflow_settings_save", { settings: host.state.workflow.settings, expectedRevision: host.state.workflow.revision })
      await user.click(undo)
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.state.workflow.settings.viewMode).not.toBe(before)
    },
    TEST_MS,
  )
})
