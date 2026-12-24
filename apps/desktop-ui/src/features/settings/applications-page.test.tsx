/**
 * Settings › Applications (PREP-FR-01, PREP-FR-02, PREP-FR-04; J41 S15–S16a,
 * J23 S8) over the stateful mocked settings host, with the profile writes
 * and `prepare_profile_detect` answered here: detected applications offered
 * as profiles without duplicates, a failed detection told apart from none,
 * the name following the chosen application until typed, refusals under
 * their field, the corrections route per profile, and the default View mode
 * saved from this page.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { CorrectionRoute, DetectedApplication, Profile, ProfileInput } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, nativePath, refusal, settingsHost } from "./__fixtures__/settings-host"
import { correctionsText, executableName } from "./applications-page"
import { nativeWire, textWire } from "@/lib/native-path"

const TEST_MS = 30_000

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

const SIRIL: DetectedApplication = { name: "Siril", kind: "siril", executable: nativePath("/Applications/Siril.app") }
const PIXINSIGHT: DetectedApplication = { name: "PixInsight", kind: "wbpp", executable: nativePath("/Applications/PixInsight.app") }

/** The settings host plus profile create and detection; `detect` is the detection answer, or "fail". */
function serve(opts: { detect?: DetectedApplication[] | "fail"; profiles?: Profile[]; detectAfterMs?: number; profilesAfterMs?: number } = {}) {
  const host = settingsHost(catalog(opts.profiles ? { profiles: opts.profiles } : {}))
  const created: ProfileInput[] = []
  mockIPC((command, args) => {
    const a = (args ?? {}) as Record<string, unknown>
    if (command === "prepare_profile_detect") {
      if (opts.detect === "fail") throw refusal("persistence_failure")
      if (opts.detectAfterMs) return new Promise((resolve) => setTimeout(() => resolve(opts.detect ?? []), opts.detectAfterMs))
      return opts.detect ?? []
    }
    if (command === "prepare_profiles" && opts.profilesAfterMs) {
      return new Promise((resolve) => setTimeout(() => resolve(host.handler(command, args)), opts.profilesAfterMs))
    }
    if (command === "prepare_profile_create") {
      const answer = host.handler(command, args)
      if (answer instanceof Promise) return answer
      const input = a.input as ProfileInput
      created.push(input)
      const profile: Profile = { id: `prof-${created.length + 1}`, name: input.name, kind: input.kind, executable: input.executable, args: input.args ?? [], correctionRoute: "patched_copies", capabilityEvidence: {}, revision: 1, createdAt: "2026-01-02T00:00:00Z", updatedAt: "2026-01-02T00:00:00Z" }
      host.state.profiles = [...host.state.profiles, profile]
      return profile
    }
    return host.handler(command, args)
  })
  return { host, created }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  return userEvent.setup()
}

const named = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}…?$`)

/** Opens a detected row's menu and says whether it offers Add; Escape closes it. */
async function offersAdd(user: ReturnType<typeof userEvent.setup>, row: HTMLElement) {
  await user.click(within(row).getAllByRole("button").at(-1)!)
  await screen.findByRole("menuitem", { name: named(m.settings_edit()) })
  const add = screen.queryByRole("menuitem", { name: named(m.apps_add()) }) !== null
  await user.keyboard("{Escape}")
  return add
}

async function openAdd(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: named(m.apps_add()) }))
  return screen.findByRole("dialog", { name: m.apps_add() })
}

describe("Settings › Applications", () => {
  it(
    "lists detected applications and offers Add only for one no profile uses",
    async () => {
      serve({ detect: [PIXINSIGHT, SIRIL] })
      const user = renderAt("/settings/applications")
      const detected = await screen.findByRole("table", { name: m.apps_detected() })
      const saved = within(detected).getByRole("row", { name: /PixInsight/ })
      // The detected PixInsight is the saved profile: it names it and offers nothing to add.
      expect(within(saved).getAllByText("PixInsight")).toHaveLength(2)
      expect(await offersAdd(user, saved)).toBe(false)
      const siril = within(detected).getByRole("row", { name: /Siril/ })
      await user.click(within(siril).getAllByRole("button").at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: named(m.apps_add()) }))
      const dialog = await screen.findByRole("dialog", { name: m.apps_add() })
      expect(within(dialog).getByRole("textbox", { name: m.apps_name() })).toHaveValue("Siril")
      expect(within(dialog).getByRole("textbox", { name: m.apps_col_path() })).toHaveValue("/Applications/Siril.app")
    },
    TEST_MS,
  )

  it(
    "keeps Save available with the name cleared: it focuses the Name field and saves nothing (FR-046)",
    async () => {
      const { created } = serve({ detect: [SIRIL] })
      const user = renderAt("/settings/applications")
      const detected = await screen.findByRole("table", { name: m.apps_detected() })
      const siril = within(detected).getByRole("row", { name: /Siril/ })
      await user.click(within(siril).getAllByRole("button").at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: named(m.apps_add()) }))
      const dialog = await screen.findByRole("dialog", { name: m.apps_add() })
      const name = within(dialog).getByRole("textbox", { name: m.apps_name() })
      await user.clear(name)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(name).toHaveFocus()
      expect(name).toBeInvalid()
      expect(created).toEqual([])
    },
    TEST_MS,
  )

  it(
    "edits the launch arguments of a detected application a profile already records, with no Add",
    async () => {
      const siril: Profile = { ...catalog().profiles[0]!, id: "prof-siril", name: "Siril", kind: "siril", executable: SIRIL.executable, args: [] }
      serve({ detect: [SIRIL], profiles: [siril] })
      const user = renderAt("/settings/applications")
      const detected = await screen.findByRole("table", { name: m.apps_detected() })
      const row = within(detected).getByRole("row", { name: /Siril/ })
      await user.click(within(row).getAllByRole("button").at(-1)!)
      expect(screen.queryByRole("menuitem", { name: named(m.apps_add()) })).not.toBeInTheDocument()
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_edit_title({ name: "Siril" }) })
      expect(within(dialog).getByRole("textbox", { name: m.apps_launch_arguments() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "offers no Add for an application the profile list already holds when it is read before the detection answers",
    async () => {
      // The backend records detected applications before it answers the list, so the list read leads.
      const siril: Profile = { ...catalog().profiles[0]!, id: "prof-siril", name: "Siril", kind: "siril", executable: SIRIL.executable, args: [] }
      serve({ detect: [SIRIL], profiles: [siril], detectAfterMs: 150 })
      const user = renderAt("/settings/applications")
      await screen.findByRole("table", { name: m.apps_list_title() })
      const detected = await screen.findByRole("table", { name: m.apps_detected() })
      const row = within(detected).getByRole("row", { name: /Siril/ })
      expect(await offersAdd(user, row)).toBe(false)
    },
    TEST_MS,
  )

  it(
    "offers no Add for a detected application while the profile list has not been read",
    async () => {
      // Detection answers first; the list that holds the application is still pending.
      const siril: Profile = { ...catalog().profiles[0]!, id: "prof-siril", name: "Siril", kind: "siril", executable: SIRIL.executable, args: [] }
      serve({ detect: [SIRIL], profiles: [siril], profilesAfterMs: 400 })
      const user = renderAt("/settings/applications")
      const detected = await screen.findByRole("table", { name: m.apps_detected() })
      const row = within(detected).getByRole("row", { name: /Siril/ })
      expect(within(row).queryByRole("button")).not.toBeInTheDocument()
      await screen.findByRole("table", { name: m.apps_list_title() })
      expect(await offersAdd(user, within(await screen.findByRole("table", { name: m.apps_detected() })).getByRole("row", { name: /Siril/ }))).toBe(false)
    },
    TEST_MS,
  )

  it(
    "tells a failed detection apart from none found",
    async () => {
      serve({ detect: [] })
      renderAt("/settings/applications")
      expect(await screen.findByText(m.apps_none_detected())).toBeInTheDocument()
      cleanup()
      serve({ detect: "fail" })
      renderAt("/settings/applications")
      await screen.findByRole("table", { name: m.apps_list_title() })
      await waitFor(() => expect(screen.getAllByRole("button", { name: m.verb_retry() }).length).toBeGreaterThan(0))
      expect(screen.queryByText(m.apps_none_detected())).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "names a new profile after the located application until the user types a name",
    async () => {
      const { host, created } = serve()
      const user = renderAt("/settings/applications")
      const dialog = await openAdd(user)
      const name = within(dialog).getByRole("textbox", { name: m.apps_name() })
      host.state.picked = nativePath("/Applications/Siril.app")
      await user.click(within(dialog).getByRole("button", { name: m.apps_locate_action() }))
      await waitFor(() => expect(name).toHaveValue("Siril"))
      await user.clear(name)
      await user.type(name, "My Siril")
      host.state.picked = nativePath("/opt/siril/bin/siril")
      await user.click(within(dialog).getByRole("button", { name: m.apps_change_action() }))
      await waitFor(() => expect(within(dialog).getByRole("textbox", { name: m.apps_col_path() })).toHaveValue("/opt/siril/bin/siril"))
      expect(name).toHaveValue("My Siril")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(created).toHaveLength(1))
      expect(created[0]).toMatchObject({ name: "My Siril", executable: { display: "/opt/siril/bin/siril" } })
    },
    TEST_MS,
  )

  it(
    "refuses a taken name and a taken executable with the same arguments under their fields",
    async () => {
      const { host, created } = serve()
      const user = renderAt("/settings/applications")
      const dialog = await openAdd(user)
      const name = within(dialog).getByRole("textbox", { name: m.apps_name() })
      await user.type(name, "pixinsight")
      expect(name).toHaveAccessibleDescription(m.apps_refused_name_taken({ name: "pixinsight" }))
      await user.clear(name)
      await user.type(name, "PI copy")
      host.state.picked = nativePath("/Applications/PixInsight.app")
      await user.click(within(dialog).getByRole("button", { name: m.apps_locate_action() }))
      await user.type(within(dialog).getByRole("textbox", { name: m.apps_launch_arguments() }), "{{view}")
      const path = within(dialog).getByRole("textbox", { name: m.apps_col_path() })
      await waitFor(() => expect(path).toHaveAccessibleDescription(m.apps_refused_launch_taken({ name: "PixInsight" })))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(created).toHaveLength(0)
    },
    TEST_MS,
  )

  it(
    "shows the library's executable refusal under the path field",
    async () => {
      const { host } = serve()
      const user = renderAt("/settings/applications")
      const dialog = await openAdd(user)
      await user.type(within(dialog).getByRole("textbox", { name: m.apps_name() }), "Other")
      host.state.picked = nativePath("/Applications/Other.app")
      await user.click(within(dialog).getByRole("button", { name: m.apps_locate_action() }))
      host.fail("prepare_profile_create", "invalid_input", "none", "executable")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      const path = within(dialog).getByRole("textbox", { name: m.apps_col_path() })
      await waitFor(() => expect(path).toHaveAccessibleDescription(m.form_field_refused()))
    },
    TEST_MS,
  )

  it(
    "keeps both list headings, each with its own Retry, when both reads fail",
    async () => {
      mockIPC((command) => {
        if (command === "prepare_profiles" || command === "prepare_profile_detect") throw refusal("persistence_failure")
        return settingsHost(catalog()).handler(command, undefined)
      })
      renderAt("/settings/applications")
      const profiles = await screen.findByRole("region", { name: "Profiles" })
      const detected = await screen.findByRole("region", { name: "Detected" })
      await waitFor(() => expect(within(profiles).getByRole("button", { name: "Retry" })).toBeInTheDocument())
      await waitFor(() => expect(within(detected).getByRole("button", { name: "Retry" })).toBeInTheDocument())
      expect(within(profiles).getByRole("heading", { name: "Profiles" })).toBeInTheDocument()
      expect(within(detected).getByRole("heading", { name: "Detected" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "names how each profile receives corrected values",
    async () => {
      const base = catalog().profiles[0]!
      const configured: Profile = { ...base, id: "prof-2", name: "Siril", kind: "siril", executable: nativePath("/Applications/Siril.app"), capabilityEvidence: { proofs: [{ capability: "configuration", evidence: "siril-script.ssf" }] } }
      serve({ profiles: [base, configured] })
      renderAt("/settings/applications")
      const table = await screen.findByRole("table", { name: m.apps_list_title() })
      expect(within(table).getByRole("columnheader", { name: m.apps_corrected_values() })).toBeInTheDocument()
      expect(within(table).getByRole("row", { name: /PixInsight/ })).toHaveTextContent(m.apps_corrections_copies())
      expect(within(table).getByRole("row", { name: /Siril/ })).toHaveTextContent(m.apps_corrections_copies())
      expect(within(table).getByRole("row", { name: /Siril/ })).not.toHaveTextContent("settings")
    },
    TEST_MS,
  )

  it("reads the route from the profile's correctionRoute, the field Apply plans by", () => {
    // Record<CorrectionRoute, …> fails typecheck when the wire enum gains a route this page doesn't name.
    const shown: Record<CorrectionRoute, string> = {
      patched_copies: m.apps_corrections_copies(),
      configuration: m.apps_corrections_copies(),
    }
    const base = catalog().profiles[0]!
    for (const [route, text] of Object.entries(shown) as [CorrectionRoute, string][]) {
      expect(correctionsText(m, { ...base, correctionRoute: route })).toBe(text)
    }
  })

  it(
    "saves the default View mode from Applications",
    async () => {
      const { host } = serve()
      const user = renderAt("/settings/applications")
      const field = await screen.findByRole("group", { name: m.settings_default_input_mode() })
      expect(within(field).getByRole("button", { name: m.domain_mode_symlink(), pressed: true })).toBeInTheDocument()
      await user.click(within(field).getByRole("button", { name: m.domain_mode_copy() }))
      await waitFor(() => expect(host.state.workflow.settings.viewMode).toBe("copies"))
      expect(host.sent("workflow_settings_save_undoable")).toEqual([expect.objectContaining({ expectedRevision: 5, settings: expect.objectContaining({ viewMode: "copies" }) })])
      await waitFor(() => expect(within(field).getByRole("button", { name: m.domain_mode_copy(), pressed: true })).toBeInTheDocument())
      // Existing Projects are not touched.
      expect(host.calls.some((c) => c.command.startsWith("project"))).toBe(false)
    },
    TEST_MS,
  )
})

describe("executableName", () => {
  it("drops the folders and an .app or .exe suffix", () => {
    expect(executableName(textWire("unix-bytes", "/Applications/PixInsight.app"))).toBe("PixInsight")
    expect(executableName(textWire("windows-utf16", "C:\\Program Files\\Siril\\siril.exe"))).toBe("siril")
    expect(executableName(textWire("unix-bytes", "/opt/seti/setiastrosuite"))).toBe("setiastrosuite")
  })

  it("names a byte FE folder's file and a literal `\\xFE` file apart", () => {
    const fe = nativeWire("unix-bytes", [...new TextEncoder().encode("/opt/"), 0xfe])
    const literal = textWire("unix-bytes", "/opt/\\xFE")
    expect(executableName(fe)).toBe("\\xFE")
    expect(executableName(literal)).toBe("\\\\xFE")
  })
})
