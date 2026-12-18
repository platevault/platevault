/**
 * Settings › Software update (J17 S1-S4, spec 051 US10) over a mocked library
 * host: the status line for each update phase, the offer with its version and
 * release notes, Check for updates, Install now behind a restart prompt,
 * Install on quit, the failure reasons, a build without an updater, the two
 * update preferences, and a live `update:status` push, in both locales.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { AppearancePreferences, ErrorResponse, UpdateStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { refusal, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

interface TauriInternals {
  __TAURI_INTERNALS__: { runCallback: (id: number, message: unknown) => void }
}

const PREFERENCES: AppearancePreferences = {
  theme: { mode: "fixed", theme: "platevault-dark" },
  systemThemes: { dark: "platevault-dark", light: "platevault-light" },
  language: "en-GB",
  singleKeyShortcuts: true,
  automaticUpdateChecks: true,
  releaseCandidates: false,
} as AppearancePreferences

function status(phase: UpdateStatus["phase"], over: Partial<UpdateStatus> = {}): UpdateStatus {
  return { phase, version: null, body: null, error: null, ...over }
}

/**
 * The update commands over a status the test sets; `onCheck` is what a check
 * leaves behind. Every other command goes to the Settings host. Event
 * listeners are kept so `emit` can push `update:status`.
 */
function updateHost(initial: UpdateStatus | ErrorResponse, onCheck: UpdateStatus = status("up-to-date")) {
  const settings = settingsHost()
  const listeners = new Map<number, string>()
  const calls: { command: string; args: Record<string, unknown> }[] = []
  const state = { status: initial, preferences: { ...PREFERENCES }, preferencesGate: null as Promise<void> | null, preferencesRefused: false }
  const read = () => {
    if ("code" in state.status) throw state.status
    return state.status
  }
  mockIPC((command, args) => {
    const a = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") {
      listeners.set(a.handler as number, a.event as string)
      return a.handler
    }
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: a })
    switch (command) {
      case "library_update_status":
        return read()
      case "library_update_check":
        read()
        state.status = onCheck
        return null
      case "library_update_install_now":
      case "library_update_install_on_quit":
        read()
        return null
      case "library_preferences":
        if (state.preferencesRefused) throw { code: "internal", message: "refused" }
        if (state.preferencesGate) return state.preferencesGate.then(() => ({ preferences: { ...state.preferences }, fallbacks: [] }))
        return { preferences: { ...state.preferences }, fallbacks: [] }
      case "library_change_preference": {
        const change = a.change as { field: string; enabled: boolean }
        if (change.field === "automaticUpdateChecks") state.preferences.automaticUpdateChecks = change.enabled
        if (change.field === "releaseCandidates") state.preferences.releaseCandidates = change.enabled
        return { preferences: { ...state.preferences }, fallbacks: [] }
      }
      default:
        return settings.handler(command, args)
    }
  })
  const internals = (window as unknown as TauriInternals).__TAURI_INTERNALS__
  return {
    calls,
    state,
    called: (command: string) => calls.filter((call) => call.command === command),
    emit(event: string, payload: unknown) {
      for (const [id, name] of [...listeners]) {
        if (name === event) internals.runCallback(id, { event, id, payload })
      }
    },
  }
}

function renderUpdates() {
  const history = createMemoryHistory({ initialEntries: ["/settings/updates"] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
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
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
  localStorage.clear()
})

describe("Settings › Software update", () => {
  it(
    "keeps Check for updates off until the stored release-candidate preference is read",
    async () => {
      let release = () => {}
      const host = updateHost(status("idle"))
      host.state.preferences.releaseCandidates = true
      host.state.preferencesGate = new Promise<void>((resolve) => (release = resolve))
      const user = renderUpdates()
      expect(await screen.findByText(m.updates_not_checked())).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.updates_check_action() })).toBeNull()
      release()
      await user.click(await screen.findByRole("button", { name: m.updates_check_action() }))
      expect(host.called("library_update_check")).toEqual([{ command: "library_update_check", args: { includeCandidates: true } }])
    },
    TEST_MS,
  )

  it(
    "offers no check while the stored preferences are refused",
    async () => {
      const host = updateHost(status("idle"))
      host.state.preferencesRefused = true
      renderUpdates()
      expect(await screen.findByText(m.updates_not_checked())).toBeInTheDocument()
      await waitFor(() => expect(host.called("library_preferences").length).toBeGreaterThan(0))
      expect(screen.queryByRole("button", { name: m.updates_check_action() })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "is a General section; before any check it says so, and Check for updates lands on the result",
    async () => {
      const host = updateHost(status("idle"))
      const user = renderUpdates()
      expect(await screen.findByRole("heading", { level: 2, name: m.settings_updates() })).toBeInTheDocument()
      const sections = screen.getByRole("navigation", { name: m.settings_sections() })
      expect(within(sections).getByRole("link", { name: m.settings_updates() })).toBeInTheDocument()
      expect(await screen.findByText(m.updates_not_checked())).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.updates_check_action() }))
      expect(await screen.findByText(m.updates_up_to_date())).toBeInTheDocument()
      expect(host.called("library_update_check")).toEqual([{ command: "library_update_check", args: { includeCandidates: false } }])
      expect(host.called("library_update_install_now")).toEqual([])
      expect(host.called("library_update_install_on_quit")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "offers a found release with its version and notes; Install now asks to restart first, Install on quit does not",
    async () => {
      const host = updateHost(status("available", { version: "0.7.0", body: "Faster scans." }))
      const user = renderUpdates()
      expect(await screen.findByText(m.updates_available({ version: "0.7.0" }))).toBeInTheDocument()
      expect(screen.getByText("Faster scans.")).toBeInTheDocument()
      expect(screen.getByText(m.updates_notes())).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.updates_check_action() })).toBeNull()

      await user.click(screen.getByRole("button", { name: `${m.updates_install_now_action()}…` }))
      const dialog = await screen.findByRole("alertdialog")
      expect(within(dialog).getByText(m.updates_restart_title({ version: "0.7.0" }))).toBeInTheDocument()
      expect(host.called("library_update_install_now")).toEqual([])
      await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      expect(host.called("library_update_install_now")).toEqual([])

      await user.click(screen.getByRole("button", { name: `${m.updates_install_now_action()}…` }))
      await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.updates_restart_confirm_action() }))
      await waitFor(() => expect(host.called("library_update_install_now")).toHaveLength(1))

      await user.click(screen.getByRole("button", { name: m.updates_install_on_quit_action() }))
      await waitFor(() => expect(host.called("library_update_install_on_quit")).toHaveLength(1))
    },
    TEST_MS,
  )

  it(
    "words each failure from its code and keeps the way to retry",
    async () => {
      updateHost(status("check-failed", { error: { code: "network" } }), status("download-failed", { version: "0.7.0", error: { code: "signature" } }))
      const user = renderUpdates()
      expect(await screen.findByText(m.updates_check_failed({ message: m.update_error_network() }))).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.apps_check_again() }))
      expect(await screen.findByText(m.updates_download_failed({ message: m.update_error_signature() }))).toBeInTheDocument()
      expect(screen.getByRole("button", { name: `${m.updates_install_now_action()}…` })).toBeInTheDocument()
      expect(screen.getByRole("button", { name: m.updates_install_on_quit_action() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "says Install on quit is set and still offers Install now; shows no actions while a step runs",
    async () => {
      const host = updateHost(status("install-on-quit", { version: "0.7.0" }))
      renderUpdates()
      expect(await screen.findByText(m.updates_queued({ version: "0.7.0" }))).toBeInTheDocument()
      expect(screen.getByRole("button", { name: `${m.updates_install_now_action()}…` })).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.updates_install_on_quit_action() })).toBeNull()
      act(() => host.emit("update:status", status("downloading", { version: "0.7.0" })))
      expect(await screen.findByText(m.updates_downloading({ version: "0.7.0" }))).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: `${m.updates_install_now_action()}…` })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "in a build with no updater, says updates are unavailable and offers no check",
    async () => {
      updateHost(refusal("provider_unavailable", "none"))
      renderUpdates()
      expect(await screen.findByText(m.updates_unavailable())).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.updates_check_action() })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "saves Check for updates automatically and Include release candidates",
    async () => {
      const host = updateHost(status("idle"))
      const user = renderUpdates()
      const automatic = await screen.findByRole("switch", { name: m.updates_automatic() })
      await waitFor(() => expect(automatic).toBeChecked())
      await user.click(automatic)
      await waitFor(() => expect(host.state.preferences.automaticUpdateChecks).toBe(false))
      await user.click(screen.getByRole("switch", { name: m.updates_candidates() }))
      await waitFor(() => expect(host.state.preferences.releaseCandidates).toBe(true))
      await waitFor(() => expect(screen.getByRole("switch", { name: m.updates_automatic() })).not.toBeChecked())
      await user.click(screen.getByRole("button", { name: m.updates_check_action() }))
      await waitFor(() => expect(host.called("library_update_check").at(-1)?.args).toEqual({ includeCandidates: true }))
    },
    TEST_MS,
  )

  it(
    "reads in pt-BR",
    async () => {
      act(() => setLocale("pt-BR"))
      updateHost(status("available", { version: "0.7.0" }))
      renderUpdates()
      expect(await screen.findByText("A atualização 0.7.0 está disponível.")).toBeInTheDocument()
      expect(screen.getByRole("button", { name: "Instalar agora…" })).toBeInTheDocument()
    },
    TEST_MS,
  )
})
