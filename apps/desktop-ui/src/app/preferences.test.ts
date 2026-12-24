import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import type { AppearancePreferences, ErrorResponse, PreferencesView, UndoToken } from "@/api/ipc"
import { m } from "@/lib/i18n"

const { toast } = vi.hoisted(() => ({ toast: vi.fn() }))
vi.mock("@/components/app/feedback", () => ({ toast }))

type Shell = typeof globalThis & { isTauri?: boolean }

const stored: AppearancePreferences = {
  theme: { mode: "fixed", theme: "gruvbox-light" },
  systemThemes: { dark: "dracula", light: "solarized-light" },
  language: "pt-BR",
  singleKeyShortcuts: false,
  automaticUpdateChecks: false,
  releaseCandidates: true,
}

/** A fresh preferences module, as a page load reads it. */
async function load() {
  return import("./preferences")
}

/** The preferences Restore defaults sets, as the store answers them. */
const defaults = (): AppearancePreferences => ({
  theme: { mode: "fixed", theme: "platevault-dark" },
  systemThemes: { dark: "platevault-dark", light: "platevault-light" },
  language: "en-GB",
  singleKeyShortcuts: true,
  automaticUpdateChecks: true,
  releaseCandidates: false,
})

/** An Undo token as the store answers one. */
const TOKEN: UndoToken = { id: "00000000-0000-4000-8000-000000000001", store: "preferences", entity: "preferences", afterVersion: 3 }

function inShell(answer: (command: string, args: unknown) => unknown): [string, unknown][] {
  const calls: [string, unknown][] = []
  ;(globalThis as Shell).isTauri = true
  mockIPC((command, args) => {
    calls.push([command, args])
    return answer(command, args)
  })
  return calls
}

/** The library's answer when the settings store can't be written. */
const UNSAVED: ErrorResponse = {
  code: "persistence_failure",
  identity: null,
  scope: null,
  retry: "retry",
  currentRevision: null,
  successors: [],
  window: null,
  correction: null,
  field: null,
  drift: null,
  identityReason: null, masterRefusal: null,
  refused: [],
}

const view = (preferences: AppearancePreferences): PreferencesView => ({ preferences, fallbacks: [] })

beforeEach(() => {
  vi.resetModules()
  toast.mockClear()
  window.localStorage.clear()
})

afterEach(() => {
  delete window.__PLATEVAULT_PREFERENCES__
  delete (globalThis as Shell).isTauri
  clearMocks()
  vi.restoreAllMocks()
})

// The test setup's matchMedia matches no query: the OS reads as light.
describe("preferences", () => {
  it("paints the preferences the shell handed over before anything renders", async () => {
    window.__PLATEVAULT_PREFERENCES__ = view(stored)
    const { getPreferences } = await load()

    expect(getPreferences()).toEqual({
      theme: "gruvbox-light",
      resolvedTheme: "gruvbox-light",
      systemThemes: { dark: "dracula", light: "solarized-light" },
      scheme: "light",
      locale: "pt-BR",
      singleKeyShortcuts: false,
    })
    const root = document.documentElement
    expect(root.dataset.theme).toBe("gruvbox-light")
    expect(root).not.toHaveClass("dark")
    expect(root.lang).toBe("pt-BR")
  })

  it("follows the handed values up with the store's own read", async () => {
    window.__PLATEVAULT_PREFERENCES__ = view(stored)
    const calls = inShell(() => view({ ...stored, theme: { mode: "system" } }))
    const { getPreferences } = await load()

    await vi.waitFor(() => expect(getPreferences().theme).toBe("system"))
    expect(getPreferences().resolvedTheme).toBe("solarized-light")
    expect(calls.map(([command]) => command)).toEqual(["library_preferences"])
  })

  it("keeps a change made before the store's read returns", async () => {
    let answer: (value: PreferencesView) => void = () => {}
    const calls = inShell((command) =>
      command === "library_preferences"
        ? new Promise<PreferencesView>((resolve) => (answer = resolve))
        : view({ ...stored, theme: { mode: "fixed", theme: "nord" } }),
    )
    const { getPreferences, setTheme } = await load()

    setTheme("nord")
    answer(view(stored))
    const changes = () => calls.filter(([command]) => command === "library_change_preference")
    await vi.waitFor(() => expect(changes()).toHaveLength(1))
    expect(getPreferences().theme).toBe("nord")
    expect(changes()[0]).toEqual(["library_change_preference", { change: { field: "theme", choice: { mode: "fixed", theme: "nord" } } }])
  })

  it("saves each change to the settings store in order, and nothing to the webview's storage", async () => {
    const calls = inShell(() => view(stored))
    const { getPreferences, setLocale, setSingleKeyShortcuts, setSystemThemes, setTheme } = await load()

    setTheme("system")
    setSystemThemes({ dark: "tokyo-night", light: "catppuccin-latte" })
    setLocale("pt-BR")
    setSingleKeyShortcuts(false)

    expect(getPreferences()).toMatchObject({ theme: "system", resolvedTheme: "catppuccin-latte", locale: "pt-BR", singleKeyShortcuts: false })
    const changes = () => calls.filter(([command]) => command === "library_change_preference")
    await vi.waitFor(() => expect(changes()).toHaveLength(4))
    expect(changes().map(([, args]) => (args as { change: unknown }).change)).toEqual([
      { field: "theme", choice: { mode: "system" } },
      { field: "systemThemes", themes: { dark: "tokyo-night", light: "catppuccin-latte" } },
      { field: "language", language: "pt-BR" },
      { field: "singleKeyShortcuts", enabled: false },
    ])
    expect(window.localStorage).toHaveLength(0)
  })

  it("says in a toast when a change can't be saved, and keeps it for this session", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    // The store's boot read answers English, so the toast is worded in en-GB.
    const english = view({ ...stored, language: "en-GB" })
    const calls = inShell((command) => (command === "library_change_preference" ? Promise.reject(UNSAVED) : english))
    const { getPreferences, setTheme } = await load()
    await vi.waitFor(() => expect(calls).toHaveLength(1))

    setTheme("nord")

    await vi.waitFor(() => expect(toast).toHaveBeenCalledTimes(1))
    expect(toast).toHaveBeenCalledWith({ message: m.settings_preference_unsaved({ reason: m.action_failure_persistence_failure() }) })
    expect(getPreferences().theme).toBe("nord")
    expect(document.documentElement.dataset.theme).toBe("nord")
    expect(window.localStorage).toHaveLength(0)
  })

  it("a failure to report an unsaved change never skips a later save", async () => {
    const logged = vi.spyOn(console, "error").mockImplementation(() => {})
    toast.mockImplementationOnce(() => {
      throw new Error("no toaster")
    })
    let saves = 0
    const calls = inShell((command) => {
      if (command !== "library_change_preference") return view(stored)
      saves += 1
      return saves === 1 ? Promise.reject(UNSAVED) : view(stored)
    })
    const { setLocale, setTheme } = await load()

    setTheme("nord")
    await vi.waitFor(() => expect(toast).toHaveBeenCalledTimes(1))
    setLocale("pt-BR")

    const changes = () => calls.filter(([command]) => command === "library_change_preference")
    await vi.waitFor(() => expect(changes()).toHaveLength(2))
    expect(changes()[1]).toEqual(["library_change_preference", { change: { field: "language", language: "pt-BR" } }])
    expect(logged).toHaveBeenCalledWith("PlateVault preferences: saving the theme preference failed", new Error("no toaster"))
  })

  it("Restore defaults returns PlateVault Dark, the PlateVault pair, English (UK) and shortcuts on", async () => {
    window.__PLATEVAULT_PREFERENCES__ = view({ ...stored, theme: { mode: "system" } })
    const calls = inShell((command) => (command === "library_restore_default_preferences" ? { view: view(defaults()), undo: TOKEN } : view(stored)))
    const { getPreferences, restoreDefaultPreferences } = await load()
    await vi.waitFor(() => expect(calls).toHaveLength(1))

    // The window shows what the store answered, and the store's Undo token is handed on.
    expect(await restoreDefaultPreferences()).toEqual({ ok: true, data: TOKEN })

    expect(getPreferences()).toEqual({
      theme: "platevault-dark",
      resolvedTheme: "platevault-dark",
      systemThemes: { dark: "platevault-dark", light: "platevault-light" },
      scheme: "dark",
      locale: "en-GB",
      singleKeyShortcuts: true,
    })
    expect(document.documentElement).toHaveClass("dark")
    await vi.waitFor(() => expect(calls).toHaveLength(2))
    expect(calls[1]?.[0]).toBe("library_restore_default_preferences")
  })

  it("a delayed Restore reply never repaints over a choice made while it was held (r4 finding 4)", async () => {
    // A store that answers as the real one does: each save moves its revision.
    let held: AppearancePreferences = { ...stored }
    let revision = 0
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => (release = resolve))
    const answer = () => ({ preferences: { ...held }, fallbacks: [], revision })
    inShell(async (command, args) => {
      if (command === "library_restore_default_preferences") {
        await gate
        held = defaults()
        revision += 1
        return { view: answer(), undo: TOKEN }
      }
      if (command === "library_change_preference") {
        const change = (args as { change: { field: string; choice?: AppearancePreferences["theme"] } }).change
        if (change.field === "theme" && change.choice) held = { ...held, theme: change.choice }
        revision += 1
      }
      return answer()
    })
    const { getPreferences, restoreDefaultPreferences, setTheme } = await load()
    await vi.waitFor(() => expect(getPreferences().theme).toBe("gruvbox-light"))

    const restoring = restoreDefaultPreferences()
    setTheme("nord")
    release()
    await restoring
    await vi.waitFor(() => expect(held.theme).toEqual({ mode: "fixed", theme: "nord" }))
    // The window shows the store after both writes: the later choice, and the defaults Restore set for the rest.
    await vi.waitFor(() => expect(getPreferences()).toMatchObject({ theme: "nord", locale: "en-GB", singleKeyShortcuts: true }))
  })

  it("a choice that failed to save survives a later refetch (r7 break-it F3)", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {})
    let held: AppearancePreferences = { ...stored, language: "en-GB" }
    let revision = 4
    const calls = inShell(async (command, args) => {
      if (command === "library_change_preference") {
        const change = (args as { change: { field: string; language?: string } }).change
        if (change.field === "theme") throw UNSAVED
        if (change.language) held = { ...held, language: change.language as AppearancePreferences["language"] }
        // Another window saved in between: this reply is two revisions on, so the store is read again.
        revision += 2
      }
      return { preferences: { ...held }, fallbacks: [], revision }
    })
    window.__PLATEVAULT_PREFERENCES__ = { preferences: { ...held }, fallbacks: [], revision: 4 }
    const { getPreferences, setLocale, setTheme } = await load()
    setTheme("nord")
    await vi.waitFor(() => expect(toast).toHaveBeenCalled())
    setLocale("pt-BR")
    await vi.waitFor(() => expect(revision).toBe(6))
    // The locale save's reply is two revisions on: the store is read again after it.
    await vi.waitFor(() => expect(calls.filter(([command]) => command === "library_preferences").length).toBeGreaterThanOrEqual(3))
    await vi.waitFor(() => expect(getPreferences().locale).toBe("pt-BR"))
    expect(getPreferences()).toMatchObject({ theme: "nord", locale: "pt-BR" })
  })

  it("a skipped save reply then a failed save still shows another window's change (r6 finding 3)", async () => {
    let held: AppearancePreferences = { ...stored, language: "en-GB" }
    let revision = 4
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => (release = resolve))
    inShell(async (command, args) => {
      if (command === "library_change_preference") {
        const change = (args as { change: { field: string; choice?: AppearancePreferences["theme"] } }).change
        if (change.field === "singleKeyShortcuts") throw UNSAVED
        if (change.choice) held = { ...held, theme: change.choice }
        revision += 1
        const reply = { preferences: { ...held }, fallbacks: [], revision }
        await gate
        return reply
      }
      return { preferences: { ...held }, fallbacks: [], revision }
    })
    window.__PLATEVAULT_PREFERENCES__ = { preferences: { ...held }, fallbacks: [], revision: 4 }
    const { getPreferences, setSingleKeyShortcuts, setTheme } = await load()
    setTheme("nord")
    setSingleKeyShortcuts(true)
    await vi.waitFor(() => expect(revision).toBe(5))
    // Another window saves pt-BR while this window's Nord reply is held.
    held = { ...held, language: "pt-BR" }
    revision += 1
    release()
    await vi.waitFor(() => expect(toast).toHaveBeenCalled())
    await vi.waitFor(() =>
      expect(getPreferences()).toMatchObject({ theme: "nord", locale: "pt-BR", singleKeyShortcuts: true }),
    )
  })

  it("a boot read skipped for a local edit is not kept silently: the next store answer shows (r5 finding 1)", async () => {
    // The page was handed en-GB; another window has since saved pt-BR at revision 5.
    let held: AppearancePreferences = { ...stored, language: "pt-BR" }
    let revision = 5
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => (release = resolve))
    inShell(async (command, args) => {
      if (command === "library_preferences") await gate
      if (command === "library_change_preference") {
        const change = (args as { change: { field: string; choice?: AppearancePreferences["theme"] } }).change
        if (change.field === "theme" && change.choice) held = { ...held, theme: change.choice }
        revision += 1
      }
      return { preferences: { ...held }, fallbacks: [], revision }
    })
    window.__PLATEVAULT_PREFERENCES__ = { preferences: { ...stored, language: "en-GB" }, fallbacks: [], revision: 4 }
    const { getPreferences, setTheme } = await load()
    setTheme("nord")
    release()
    await vi.waitFor(() => expect(getPreferences()).toMatchObject({ theme: "nord", locale: "pt-BR" }))
  })

  it("a save whose reply shows another window's write shows the store (r5 rule 4)", async () => {
    let held: AppearancePreferences = { ...stored }
    let revision = 0
    inShell((command, args) => {
      if (command === "library_change_preference") {
        const change = (args as { change: { field: string; enabled?: boolean } }).change
        if (change.field === "singleKeyShortcuts") held = { ...held, singleKeyShortcuts: change.enabled ?? false }
        revision += 1
      }
      return { preferences: { ...held }, fallbacks: [], revision }
    })
    const { getPreferences, setSingleKeyShortcuts } = await load()
    await vi.waitFor(() => expect(getPreferences().locale).toBe("pt-BR"))
    // Another window restores the defaults; this one has not heard of it.
    held = { ...defaults(), singleKeyShortcuts: false }
    revision += 1
    setSingleKeyShortcuts(true)
    await vi.waitFor(() => expect(getPreferences()).toMatchObject({ theme: "platevault-dark", locale: "en-GB", singleKeyShortcuts: true }))
  })

  it("a failed save after a skipped Restore reply shows the store with the unsaved choice (r5 rule 4)", async () => {
    let held: AppearancePreferences = { ...stored }
    let revision = 0
    let release: () => void = () => {}
    const gate = new Promise<void>((resolve) => (release = resolve))
    inShell(async (command) => {
      if (command === "library_restore_default_preferences") {
        await gate
        held = defaults()
        revision += 1
        return { view: { preferences: { ...held }, fallbacks: [], revision }, undo: TOKEN }
      }
      if (command === "library_change_preference") throw UNSAVED
      return { preferences: { ...held }, fallbacks: [], revision }
    })
    const { getPreferences, restoreDefaultPreferences, setTheme } = await load()
    await vi.waitFor(() => expect(getPreferences().locale).toBe("pt-BR"))
    const restoring = restoreDefaultPreferences()
    setTheme("nord")
    release()
    await restoring
    await vi.waitFor(() => expect(toast).toHaveBeenCalled())
    expect(getPreferences()).toMatchObject({ theme: "nord", locale: "en-GB", singleKeyShortcuts: true })
  })

  it("outside the desktop shell starts from the defaults and calls no store", async () => {
    const calls: string[] = []
    mockIPC((command) => {
      calls.push(command)
    })
    const { getPreferences, setTheme } = await load()

    expect(getPreferences()).toMatchObject({ theme: "platevault-dark", locale: "en-GB", singleKeyShortcuts: true })
    setTheme("nord")
    expect(getPreferences().theme).toBe("nord")
    await Promise.resolve()
    expect(calls).toEqual([])
  })

  it("boots in English (UK) and writes nothing when the stored language is not shipped", async () => {
    const calls = inShell(() => view({ ...stored, language: "xx-YY" as AppearancePreferences["language"] }))
    window.__PLATEVAULT_PREFERENCES__ = view({ ...stored, language: "xx-YY" as AppearancePreferences["language"] })
    const { getPreferences } = await load()

    expect(getPreferences().locale).toBe("en-GB")
    expect(document.documentElement.lang).toBe("en-GB")
    await vi.waitFor(() => expect(calls).toHaveLength(1))
    expect(calls.map(([command]) => command)).toEqual(["library_preferences"])
    expect(getPreferences().locale).toBe("en-GB")
  })
})
