/**
 * The Project's Output step over a mocked library host (070 RES-AC-24, J26
 * S5): each Result's Kind and channel… sets both through
 * `project_output_set_details`, keeps the row a Result with no acceptance,
 * shows a refusal in the dialog and works from the keyboard.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { NativePathWire, OutputObservation_Serialize, ProjectInputs_Serialize, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { resetApplyRuns } from "./apply-run"
import { ProjectPage } from "./project-page"

const P = "11111111-1111-1111-1111-111111111111"
const G1 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000

const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

const INPUTS: ProjectInputs_Serialize = {
  desired: {
    projectId: P,
    revision: 4,
    lifecycle: "open",
    settings: { mode: "copies", keywords: null, profileId: null, parent: path("/p") },
    groups: [{ id: G1, rigId: "rig", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, focalLengthMm: null, reducer: null }, framing: null, position: 0 }],
    sessions: [],
    captures: [],
  },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
}

const file = (name: string, over: Partial<OutputObservation_Serialize> = {}): OutputObservation_Serialize => ({
  path: path(name), kind: null, channel: null, panelGroupId: null, state: "settled", sizeBytes: 7, fingerprint: null, sha256: null, origin: "observed", ...over,
})

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    const answer = answers[command]
    if (answer) return answer(fields)
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
      case "library_list_locations":
      case "library_list_operations":
      case "project_previous_items":
      case "prepare_profiles":
        return []
      case "project_list":
        return [summary]
      case "project_inputs":
        return INPUTS
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_output_list":
        return [file("a.fit"), file("b.fit"), file("c.fit")]
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderOutput() {
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}?stage=output`] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
}

/** The row of `name` in the Output table. */
async function row(name: string): Promise<HTMLElement> {
  return (await screen.findByRole("rowheader", { name })).closest("tr")!
}

const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }

beforeAll(() => {
  setLocale("en-GB")
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})
afterAll(() => {
  act(() => setLocale("en-GB"))
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})

describe("Output Kind and channel", { timeout: TEST_MS }, () => {
  it("sets one Result's Kind and Channel and keeps it listed as a Result", async () => {
    const user = userEvent.setup()
    let release: () => void = () => undefined
    const held = new Promise<void>((resolve) => (release = resolve))
    const { sent } = host({
      project_output_set_details: async (args) => {
        await held
        return file("b.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null })
      },
    })
    renderOutput()
    await user.click(within(await row("b.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "b.fit" }) })
    await user.click(within(dialog).getByRole("combobox", { name: m.output_label_kind({ name: "b.fit" }) }))
    await user.click(await screen.findByRole("option", { name: m.domain_result_channel_product() }))
    await user.type(within(dialog).getByRole("textbox", { name: m.output_label_channel({ name: "b.fit" }) }), " Ha ")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(sent("project_output_set_details")[0]!.args).toEqual({ projectId: P, path: path("b.fit"), kind: { kind: "channel_product" }, channel: "Ha" })
    expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-busy", "true")
    release()
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(within(await row("b.fit")).getByText(`${m.domain_result_channel_product()} · Ha`)).toBeInTheDocument()
    expect(sent("project_output_rescan")).toHaveLength(0)
  })

  it("names an Other kind and clears the Channel, from the keyboard", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_output_list: () => [file("a.fit", { kind: { kind: "final_image" }, channel: "L" })],
      project_output_set_details: (args) => file("a.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }),
    })
    renderOutput()
    within(await row("a.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }).focus()
    await user.keyboard("{Enter}")
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "a.fit" }) })
    within(dialog).getByRole("combobox", { name: m.output_label_kind({ name: "a.fit" }) }).focus()
    await user.keyboard("{Enter}")
    await screen.findByRole("option", { name: m.domain_result_other() })
    await user.keyboard("{End}{Enter}")
    expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")
    await user.type(await within(dialog).findByRole("textbox", { name: m.output_kind_name() }), "Starless")
    await user.clear(within(dialog).getByRole("textbox", { name: m.output_label_channel({ name: "a.fit" }) }))
    within(dialog).getByRole("button", { name: m.settings_save() }).focus()
    await user.keyboard("{Enter}")
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(sent("project_output_set_details")[0]!.args).toMatchObject({ kind: { kind: "other", label: "Starless" }, channel: null })
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(within(await row("a.fit")).getByText("Starless")).toBeInTheDocument()
  })

  it("keeps the dialog open with the library's refusal", async () => {
    const user = userEvent.setup()
    host({ project_output_set_details: () => Promise.reject({ code: "not_found", identity: P, params: {} }) })
    renderOutput()
    await user.click(within(await row("c.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "c.fit" }) })
    await user.type(within(dialog).getByRole("textbox", { name: m.output_label_channel({ name: "c.fit" }) }), "OIII")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument()
    expect(screen.getByRole("dialog")).toBeInTheDocument()
    expect(screen.queryByText("OIII")).toBeNull()
  })
})
