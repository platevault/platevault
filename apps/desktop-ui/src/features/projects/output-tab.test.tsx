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
import type { NativePathWire, OutputObservation_Serialize, ProcessingMasterListing, ProjectInputs_Serialize, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { nativeWire } from "@/lib/native-path"
import { formatBytes } from "@/lib/format"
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
    groups: [{ id: G1, rigId: "rig", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: [] }],
    sessions: [],
    captures: [],
  },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
  heldFrames: [],
}

const file = (name: string, over: Partial<OutputObservation_Serialize> = {}): OutputObservation_Serialize => ({
  path: path(name), kind: null, channel: null, panelGroupId: null, state: "settled", sizeBytes: 7, fingerprint: null, sha256: null, origin: "observed", ...over,
})

type Answer = (args: Record<string, unknown>) => unknown

/** The library's structured refusal with `code`, as `ErrorResponse` carries it. */
const refusal = (code: string) => ({ code, identity: P, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null })

const samePath = (a: NativePathWire, b: NativePathWire) => a.encoding === b.encoding && a.payload.length === b.payload.length && a.payload.every((unit, i) => unit === b.payload[i])

/**
 * A library host whose Output list is `rows`: a save persists its Kind and
 * Channel on the row whose path matches by encoding and payload, as the
 * library does, so the refetch after a save supplies the saved row.
 */
function host(answers: Record<string, Answer> = {}, rows: OutputObservation_Serialize[] = [file("a.fit"), file("b.fit"), file("c.fit")]) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  const persist = (args: Record<string, unknown>, saved: unknown) => {
    if (saved && typeof saved === "object" && "path" in saved) {
      const at = rows.findIndex((f) => samePath(f.path, args.path as NativePathWire))
      if (at >= 0) rows[at] = { ...rows[at]!, kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }
    }
    return saved
  }
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    const answer = answers[command]
    if (answer) {
      const answered = answer(fields)
      if (command !== "project_output_set_details") return answered
      return answered instanceof Promise ? answered.then((saved) => persist(fields, saved)) : persist(fields, answered)
    }
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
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
        return rows.map((f) => ({ ...f }))
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command), rows }
}

function renderOutput() {
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}?stage=output`] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
}

/** Pick `option` in the dropdown `label` of `dialog`. */
async function pick(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement, label: string, option: string) {
  await user.click(within(dialog).getByRole("combobox", { name: label }))
  await user.click(await screen.findByRole("option", { name: option }))
}

/** The row of `name` in the Output table. */
async function row(name: string): Promise<HTMLElement> {
  return (await screen.findByRole("rowheader", { name })).closest("tr")!
}

/** The cell of `tr` under the column headed `header`, found by its position among the table's column headers. */
function cellUnder(tr: HTMLElement, header: string): HTMLElement {
  const heads = within(tr.closest("table")!).getAllByRole("columnheader")
  const at = heads.findIndex((h) => h.textContent?.trim() === header)
  expect(at, `a column headed ${header}`).toBeGreaterThanOrEqual(0)
  return tr.children[at] as HTMLElement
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
    await pick(user, dialog, m.output_label_kind({ name: "b.fit" }), m.domain_result_channel_product())
    await pick(user, dialog, m.output_label_channel({ name: "b.fit" }), "Ha")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(sent("project_output_set_details")[0]!.args).toEqual({ projectId: P, path: path("b.fit"), kind: { kind: "channel_product" }, channel: "Ha" })
    expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-busy", "true")
    release()
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(within(await row("b.fit")).getByRole("combobox", { name: m.output_label_kind({ name: "b.fit" }) })).toHaveTextContent(m.domain_result_channel_product())
    expect(within(await row("b.fit")).getByRole("combobox", { name: m.output_label_channel({ name: "b.fit" }) })).toHaveTextContent("Ha")
    expect(sent("project_output_rescan")).toHaveLength(0)
  })

  it("names an Other kind and clears the Channel, from the keyboard", async () => {
    const user = userEvent.setup()
    const { sent } = host(
      { project_output_set_details: (args) => file("a.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }) },
      [file("a.fit", { kind: { kind: "final_image" }, channel: "L" })],
    )
    renderOutput()
    within(await row("a.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }).focus()
    await user.keyboard("{Enter}")
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "a.fit" }) })
    within(dialog).getByRole("combobox", { name: m.output_label_kind({ name: "a.fit" }) }).focus()
    await user.keyboard("{Enter}")
    await screen.findByRole("option", { name: m.domain_result_other() })
    await user.keyboard("{End}{Enter}")
    // FR-046: Save stays enabled; choosing it with no Kind name marks that field, focuses it and writes nothing.
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    const kindName = await within(dialog).findByRole("textbox", { name: m.output_kind_name() })
    expect(kindName).toHaveAccessibleDescription(m.output_refused_kind_name())
    expect(kindName).toHaveFocus()
    expect(sent("project_output_set_details")).toHaveLength(0)
    await user.type(kindName, "Starless")
    await pick(user, dialog, m.output_label_channel({ name: "a.fit" }), m.status_not_set())
    within(dialog).getByRole("button", { name: m.settings_save() }).focus()
    await user.keyboard("{Enter}")
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(sent("project_output_set_details")[0]!.args).toMatchObject({ kind: { kind: "other", label: "Starless" }, channel: null })
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(within(await row("a.fit")).getByText("Starless")).toBeInTheDocument()
  })

  it("keeps the dialog open with the library's refusal", async () => {
    const user = userEvent.setup()
    host({ project_output_set_details: () => Promise.reject(refusal("not_found")) })
    renderOutput()
    await user.click(within(await row("c.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "c.fit" }) })
    await pick(user, dialog, m.output_label_channel({ name: "c.fit" }), "OIII")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(m.action_failure_not_found())
    expect(screen.getByRole("dialog")).toBeInTheDocument()
    expect(within(screen.getByRole("rowheader", { name: "c.fit", hidden: true }).closest("tr")!).queryByText("OIII")).toBeNull()
  })

  it("shows the library's typed refusal of an unknown Kind as invalid input", async () => {
    const user = userEvent.setup()
    host({ project_output_set_details: () => Promise.reject(refusal("invalid_input")) })
    renderOutput()
    await user.click(within(await row("c.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "c.fit" }) })
    await pick(user, dialog, m.output_label_kind({ name: "c.fit" }), m.domain_result_final_image())
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(m.action_failure_invalid_input())
  })

  it("offers every Kind RES-FR-01 names and the Channels, and sends a named Channel", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_output_set_details: (args) => file("a.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }) })
    renderOutput()
    await user.click(within(await row("a.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "a.fit" }) })
    await user.click(within(dialog).getByRole("combobox", { name: m.output_label_kind({ name: "a.fit" }) }))
    const kinds = (await screen.findAllByRole("option")).map((o) => o.textContent)
    expect(kinds).toEqual([m.status_not_set(), m.domain_result_final_image(), m.domain_result_linear_integration(), m.domain_result_channel_product(), m.common_mosaic_panel(), m.domain_result_assembled_mosaic(), m.domain_result_other()])
    await user.click(screen.getByRole("option", { name: m.domain_result_assembled_mosaic() }))
    await user.click(within(dialog).getByRole("combobox", { name: m.output_label_channel({ name: "a.fit" }) }))
    const channels = (await screen.findAllByRole("option")).map((o) => o.textContent)
    expect(channels).toEqual([m.status_not_set(), "L", "R", "G", "B", "Ha", "SII", "OIII", m.domain_result_other()])
    await user.click(screen.getByRole("option", { name: m.domain_result_other() }))
    // FR-046: Save stays enabled; choosing it with no Channel name marks that field, focuses it and writes nothing.
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    const channelName = await within(dialog).findByRole("textbox", { name: m.output_channel_name() })
    expect(channelName).toHaveAccessibleDescription(m.output_refused_channel_name())
    expect(channelName).toHaveFocus()
    expect(sent("project_output_set_details")).toHaveLength(0)
    await user.type(channelName, " HOO ")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(sent("project_output_set_details")[0]!.args).toMatchObject({ kind: { kind: "assembled_mosaic" }, channel: "HOO" })
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(within(await row("a.fit")).getByRole("combobox", { name: m.output_label_kind({ name: "a.fit" }) })).toHaveTextContent(m.domain_result_assembled_mosaic())
    expect(within(await row("a.fit")).getByRole("combobox", { name: m.output_label_channel({ name: "a.fit" }) })).toHaveTextContent("HOO")
  })

  it("keeps a Channel outside the list as a choice", async () => {
    const user = userEvent.setup()
    host({}, [file("a.fit", { channel: "Hβ" })])
    renderOutput()
    await user.click(within(await row("a.fit")).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "a.fit" }) })
    expect(within(dialog).getByRole("combobox", { name: m.output_label_channel({ name: "a.fit" }) })).toHaveTextContent("Hβ")
  })

  it("saves only its own row when two names display alike, and a later list wins", async () => {
    const user = userEvent.setup()
    // The library displays both as U+FFFD; the rows spell each byte, so they read apart.
    const display = "\uFFFD.fit"
    const shown = ["\\x80.fit", "\\x81.fit"] as const
    const first: NativePathWire = { encoding: "unix-bytes", payload: [0x80, 0x2e, 0x66, 0x69, 0x74], display }
    const second: NativePathWire = { encoding: "unix-bytes", payload: [0x81, 0x2e, 0x66, 0x69, 0x74], display }
    const rows = [file("x", { path: first, sizeBytes: 100 }), file("x", { path: second, sizeBytes: 100 })]
    const { sent } = host(
      {
        project_output_set_details: (args) => {
          const saved = { ...rows.find((f) => samePath(f.path, args.path as NativePathWire))!, kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }
          // A rescan lands while the save runs: the next list says 200 bytes, the save reply still 100.
          rows.forEach((f) => (f.sizeBytes = 200))
          return { ...saved, sizeBytes: 100 }
        },
      },
      rows,
    )
    renderOutput()
    const rowsShown = () => shown.map((name) => screen.getByRole("rowheader", { name }).closest("tr")!)
    await waitFor(() => expect(rowsShown()).toHaveLength(2))
    await user.click(within(rowsShown()[0]!).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    let dialog = await screen.findByRole("dialog")
    await pick(user, dialog, m.output_label_kind({ name: shown[0] }), m.domain_result_final_image())
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(sent("project_output_set_details")[0]!.args.path).toEqual(first)
    expect(rowsShown().map((r) => within(r).queryByText(formatBytes(200)) !== null)).toEqual([true, true])
    expect(rowsShown().filter((r) => within(r).queryByText(m.domain_result_final_image()) !== null)).toHaveLength(1)
    const other = rowsShown().find((r) => within(r).queryByText(m.domain_result_final_image()) === null)!
    await user.click(within(other).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    dialog = await screen.findByRole("dialog")
    await pick(user, dialog, m.output_label_kind({ name: shown[1] }), m.domain_result_linear_integration())
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(2))
    expect(sent("project_output_set_details")[1]!.args.path).toEqual(second)
    expect(rows.map((f) => f.kind?.kind)).toEqual(["final_image", "linear_integration"])
  })
})

describe("Output listing (RES-AC-01, 02, 11, 23, 27)", { timeout: TEST_MS }, () => {
  it("reads Still being written in the State cell of a settling row, and nowhere else in it", async () => {
    host({}, [file("final.tif"), file("growing.tif", { state: "settling" })])
    renderOutput()
    const growing = await row("growing.tif")
    expect(cellUnder(growing, m.dialog_col_status()).textContent).toBe("Still being written")
    expect(cellUnder(growing, m.common_mosaic_panel()).textContent).toBe("–")
    const final = await row("final.tif")
    expect(cellUnder(final, m.dialog_col_status()).textContent).toBe(m.output_settled())
    expect(cellUnder(final, m.common_mosaic_panel()).textContent).toBe("–")
    expect(within(final).queryByText("Still being written")).toBeNull()
    expect(within(final).queryByRole("button", { name: /accept/i })).toBeNull()
    expect(within(growing).queryByRole("button", { name: /accept/i })).toBeNull()
  })

  it("names the panel group in the Panel cell of the row, and the state in its State cell", async () => {
    host({}, [file("Panels/Panel-1/stack.xisf", { panelGroupId: G1, state: "settling" }), file("mosaic.tif")])
    renderOutput()
    const panel = await row("Panels/Panel-1/stack.xisf")
    expect(cellUnder(panel, m.common_mosaic_panel()).textContent).toBe("Rig · Framing 1")
    expect(cellUnder(panel, m.dialog_col_status()).textContent).toBe("Still being written")
    const mosaic = await row("mosaic.tif")
    expect(cellUnder(mosaic, m.common_mosaic_panel()).textContent).toBe("–")
    expect(cellUnder(mosaic, m.dialog_col_status()).textContent).toBe(m.output_settled())
  })

  it("lists a file in a subfolder by its path relative to Output/", async () => {
    host({}, [file("final/x.tif"), file("drafts/y.tif")])
    renderOutput()
    expect(await screen.findByRole("rowheader", { name: "final/x.tif" })).toBeInTheDocument()
    expect(screen.getByRole("rowheader", { name: "drafts/y.tif" })).toBeInTheDocument()
  })

  it("replaces the listing with the Rescan reply: the new file appears and the old one is gone", async () => {
    const user = userEvent.setup()
    let rescanned = false
    // After the rescan the list never answers, so background polling cannot supply the expected rows.
    const { sent } = host({
      project_output_list: () => (rescanned ? new Promise(() => undefined) : [file("old.tif")]),
      project_output_rescan: () => {
        rescanned = true
        return [file("new.tif")]
      },
    })
    renderOutput()
    await row("old.tif")
    await user.click((await screen.findAllByRole("button", { name: m.common_more() })).at(-1)!)
    await user.click(await screen.findByRole("menuitem", { name: m.output_rescan() }))
    await waitFor(() => expect(sent("project_output_rescan")).toHaveLength(1))
    expect(sent("project_output_rescan")[0]!.args).toEqual({ projectId: P })
    expect(await screen.findByRole("rowheader", { name: "new.tif" })).toBeInTheDocument()
    await waitFor(() => expect(screen.queryByRole("rowheader", { name: "old.tif" })).toBeNull())
  })

  it("sends the picked source and the relative name, refuses a colliding name in the dialog, and lists the retried copy", async () => {
    const user = userEvent.setup()
    const source = path("/p/Processing/WBPP/master/masterLight.xisf")
    const rows = [file("masterLight.xisf")]
    const { sent } = host(
      {
        library_pick_file_in: () => source,
        project_copy_to_output: (args) => {
          const name = args.name as NativePathWire
          if (rows.some((f) => f.path.display === name.display)) return Promise.reject(refusal("invalid_input"))
          const copied = file(name.display, { path: name, origin: "copied" })
          rows.push(copied)
          return copied
        },
      },
      rows,
    )
    renderOutput()
    await user.click(await screen.findByRole("button", { name: `${m.project_copy_to_output()}…` }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: `${m.verb_choose()}…` }))
    const nameField = within(dialog).getByLabelText(m.output_name_in_output()) as HTMLInputElement
    await waitFor(() => expect(nameField.value).toBe("masterLight.xisf"))
    expect((within(dialog).getByLabelText(m.output_source()) as HTMLInputElement).value).toBe("/p/Processing/WBPP/master/masterLight.xisf")
    await user.click(within(dialog).getByRole("button", { name: m.project_copy_to_output() }))
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(m.action_failure_invalid_input())
    expect(sent("project_copy_to_output")[0]!.args).toEqual({ projectId: P, source, name: path("masterLight.xisf") })
    expect(screen.getByRole("dialog")).toBeInTheDocument()
    expect(screen.getAllByRole("rowheader", { name: "masterLight.xisf", hidden: true })).toHaveLength(1)
    await user.clear(nameField)
    await user.type(nameField, "masterLight-v2.xisf")
    await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
    expect(await screen.findByRole("rowheader", { name: "masterLight-v2.xisf" })).toBeInTheDocument()
    expect(sent("project_copy_to_output")).toHaveLength(2)
    expect(sent("project_copy_to_output")[1]!.args).toEqual({ projectId: P, source, name: path("masterLight-v2.xisf") })
    expect(screen.getAllByRole("rowheader", { name: "masterLight.xisf" })).toHaveLength(1)
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  })

  it("copies under the picked file's own native name when its suggestion starts with a space and is left as it is", async () => {
    const user = userEvent.setup()
    const own = [0x20, ...new TextEncoder().encode("M31"), 0xfe, ...new TextEncoder().encode(".fits")]
    const source = nativeWire("unix-bytes", [...new TextEncoder().encode("/p/Processing/"), ...own])
    const rows = [file("masterLight.xisf")]
    const { sent } = host({ library_pick_file_in: () => source, project_copy_to_output: (args) => file("copied", { path: args.name as NativePathWire, origin: "copied" }) }, rows)
    renderOutput()
    await user.click(await screen.findByRole("button", { name: `${m.project_copy_to_output()}…` }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: `${m.verb_choose()}…` }))
    const nameField = within(dialog).getByLabelText(m.output_name_in_output()) as HTMLInputElement
    await waitFor(() => expect(nameField.value).not.toBe(""))
    await user.click(within(dialog).getByRole("button", { name: m.project_copy_to_output() }))
    await waitFor(() => expect(sent("project_copy_to_output")).toHaveLength(1))
    expect((sent("project_copy_to_output")[0]!.args.name as NativePathWire).payload).toEqual(own)
  })
})

describe("Output cells, Copy to Output and a closed Project", { timeout: TEST_MS }, () => {
  it("keeps the File column at a floor and the Kind and Channel selects narrow", async () => {
    host()
    renderOutput()
    const r = await row("b.fit")
    const name = within(r).getByText("b.fit")
    expect(name.parentElement?.className).toContain("min-w-31")
    for (const label of [m.output_label_kind({ name: "b.fit" }), m.output_label_channel({ name: "b.fit" })]) {
      expect(within(r).getByRole("combobox", { name: label }).closest("td")?.className).toContain("max-w-32")
    }
  })

  it("edits Kind and Channel in the row's own cells without a dialog", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_output_set_details: (args) => file("b.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }) })
    renderOutput()
    const r = await row("b.fit")
    await pick(user, r, m.output_label_kind({ name: "b.fit" }), m.domain_result_final_image())
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(sent("project_output_set_details")[0]!.args).toEqual({ projectId: P, path: path("b.fit"), kind: { kind: "final_image" }, channel: null })
    await pick(user, await row("b.fit"), m.output_label_channel({ name: "b.fit" }), "OIII")
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(2))
    expect(sent("project_output_set_details")[1]!.args).toEqual({ projectId: P, path: path("b.fit"), kind: { kind: "final_image" }, channel: "OIII" })
    expect(screen.queryByRole("dialog")).toBeNull()
  })

  it("locks a row's cells while one of its saves is in flight, so the two cells cannot undo each other", async () => {
    const user = userEvent.setup()
    let release: () => void = () => undefined
    const held = new Promise<void>((resolve) => (release = resolve))
    const { sent } = host({ project_output_set_details: async (args) => { await held; return file("b.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }) } })
    renderOutput()
    const r = await row("b.fit")
    await pick(user, r, m.output_label_kind({ name: "b.fit" }), m.domain_result_final_image())
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(within(r).getByRole("combobox", { name: m.output_label_channel({ name: "b.fit" }) })).toBeDisabled()
    release()
    await waitFor(() => expect(within(r).getByRole("combobox", { name: m.output_label_channel({ name: "b.fit" }) })).toBeEnabled())
    await pick(user, await row("b.fit"), m.output_label_channel({ name: "b.fit" }), "G")
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(2))
    expect(sent("project_output_set_details")[1]!.args).toEqual({ projectId: P, path: path("b.fit"), kind: { kind: "final_image" }, channel: "G" })
  })

  it("shows the chosen Kind and Channel at once and keeps them until the save settles", async () => {
    const user = userEvent.setup()
    let release: () => void = () => undefined
    const held = new Promise<void>((resolve) => (release = resolve))
    const { sent } = host({ project_output_set_details: async (args) => { await held; return file("b.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }) } })
    renderOutput()
    const r = await row("b.fit")
    await pick(user, r, m.output_label_kind({ name: "b.fit" }), m.domain_result_final_image())
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(within(r).getByRole("combobox", { name: m.output_label_kind({ name: "b.fit" }) })).toHaveTextContent(m.domain_result_final_image())
    release()
    await waitFor(() => expect(within(r).getByRole("combobox", { name: m.output_label_channel({ name: "b.fit" }) })).toBeEnabled())
    expect(within(await row("b.fit")).getByRole("combobox", { name: m.output_label_kind({ name: "b.fit" }) })).toHaveTextContent(m.domain_result_final_image())
  })

  it("shows a cleared Kind as Not set while the save is held", async () => {
    const user = userEvent.setup()
    let release: () => void = () => undefined
    const held = new Promise<void>((resolve) => (release = resolve))
    const { sent } = host({ project_output_set_details: async (args) => { await held; return file("b.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null }) } }, [file("a.fit"), file("b.fit", { kind: { kind: "final_image" } }), file("c.fit")])
    renderOutput()
    const r = await row("b.fit")
    const kind = () => within(r).getByRole("combobox", { name: m.output_label_kind({ name: "b.fit" }) })
    expect(kind()).toHaveTextContent(m.domain_result_final_image())
    await pick(user, r, m.output_label_kind({ name: "b.fit" }), m.status_not_set())
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(kind()).toHaveTextContent(m.status_not_set())
    release()
    await waitFor(() => expect(kind()).toBeEnabled())
    expect(kind()).toHaveTextContent(m.status_not_set())
  })

  it("keeps a pending Channel through a refetch mid-save, then shows the fetched Channel and the error when the save fails", async () => {
    const user = userEvent.setup()
    let fail: () => void = () => undefined
    const held = new Promise<never>((_, reject) => (fail = () => reject(refusal("not_found"))))
    const { sent, rows } = host({ project_output_set_details: () => held })
    renderOutput()
    const r = await row("b.fit")
    const channel = () => within(r).getByRole("combobox", { name: m.output_label_channel({ name: "b.fit" }) })
    await pick(user, r, m.output_label_channel({ name: "b.fit" }), "G")
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    expect(channel()).toHaveTextContent("G")
    const lists = sent("project_output_list").length
    rows[1] = { ...rows[1]!, channel: "OIII" }
    await waitFor(() => expect(sent("project_output_list").length).toBeGreaterThan(lists), { timeout: 5000 })
    expect(channel()).toHaveTextContent("G")
    fail()
    await waitFor(() => expect(channel()).toBeEnabled())
    expect(channel()).toHaveTextContent("OIII")
    expect(await screen.findByText(m.action_failure_not_found())).toBeInTheDocument()
  })

  it("restores the saved Kind when the save fails, with the error", async () => {
    const user = userEvent.setup()
    host({ project_output_set_details: () => Promise.reject(refusal("not_found")) })
    renderOutput()
    const r = await row("b.fit")
    const kind = () => within(r).getByRole("combobox", { name: m.output_label_kind({ name: "b.fit" }) })
    const before = kind().textContent
    await pick(user, r, m.output_label_kind({ name: "b.fit" }), m.domain_result_final_image())
    await waitFor(() => expect(kind()).toBeEnabled())
    expect(kind().textContent).toBe(before)
    expect(await screen.findByText(m.action_failure_not_found())).toBeInTheDocument()
  })

  it("a dialog opened during a row save submits the row's current Kind, and waits for the save", async () => {
    const user = userEvent.setup()
    let release: () => void = () => undefined
    const held = new Promise<void>((resolve) => (release = resolve))
    let first = true
    const { sent } = host({
      project_output_set_details: async (args) => {
        if (first) { first = false; await held }
        return file("b.fit", { kind: args.kind as OutputObservation_Serialize["kind"], channel: args.channel as string | null })
      },
    })
    renderOutput()
    const r = await row("b.fit")
    await pick(user, r, m.output_label_kind({ name: "b.fit" }), m.domain_result_final_image())
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(1))
    await user.click(within(r).getByRole("button", { name: `${m.output_kind_channel()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.output_kind_channel_title({ name: "b.fit" }) })
    await pick(user, dialog, m.output_label_channel({ name: "b.fit" }), "Ha")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(sent("project_output_set_details")).toHaveLength(1)
    release()
    await waitFor(() => expect(within(dialog).getByRole("button", { name: m.settings_save() })).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_output_set_details")).toHaveLength(2))
    expect(sent("project_output_set_details")[1]!.args).toEqual({ projectId: P, path: path("b.fit"), kind: { kind: "final_image" }, channel: "Ha" })
  })

  it("starts Copy to Output in the Project's Processing folder", async () => {
    const user = userEvent.setup()
    const { sent } = host({ library_pick_file_in: () => null })
    renderOutput()
    await user.click(await screen.findByRole("button", { name: `${m.project_copy_to_output()}…` }))
    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: `${m.verb_choose()}…` }))
    await waitFor(() => expect(sent("library_pick_file_in")).toHaveLength(1))
    // The library resolves the folder from the Project; the caller sends only its id.
    expect(sent("library_pick_file_in")[0]!.args).toEqual({ projectId: P })
    expect(sent("library_pick_file")).toHaveLength(0)
  })

  it("marks the missing file and name on their fields when Copy is chosen with neither, focusing the file, and copies nothing (FR-046)", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    renderOutput()
    await user.click(await screen.findByRole("button", { name: `${m.project_copy_to_output()}…` }))
    const dialog = await screen.findByRole("dialog")
    const copy = within(dialog).getByRole("button", { name: m.project_copy_to_output() })
    expect(copy).not.toHaveAttribute("aria-disabled", "true")
    await user.click(copy)
    const source = within(dialog).getByRole("textbox", { name: m.output_source() })
    expect(source).toHaveAttribute("aria-invalid", "true")
    expect(source).toHaveAccessibleDescription(m.output_choose_file())
    expect(within(dialog).getByRole("textbox", { name: m.output_name_in_output() })).toHaveAccessibleDescription(m.output_refused_name())
    expect(source).toHaveFocus()
    expect(sent("project_copy_to_output")).toHaveLength(0)
  })

  it("lists the recorded Output of a Closed Project beside the locked notice", async () => {
    const { sent } = host({
      project_list: () => [{ ...summary, lifecycle: "closed" }],
      project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, lifecycle: "closed" } }),
    })
    renderOutput()
    expect(await screen.findByText(m.output_locked())).toBeInTheDocument()
    expect(await row("a.fit")).toBeInTheDocument()
    expect(screen.queryByRole("combobox", { name: m.output_label_kind({ name: "a.fit" }) })).toBeNull()
    expect(screen.queryByRole("button", { name: `${m.project_copy_to_output()}…` })).toBeNull()
    expect(sent("project_output_list").length).toBeGreaterThan(0)
    expect(sent("project_output_rescan")).toHaveLength(0)
  })

  describe("generated masters", () => {
    const SHA = "ab".repeat(32)
    const listing = (over: Partial<ProcessingMasterListing> = {}): ProcessingMasterListing => ({
      offer: { id: "o1", projectId: P, path: path("masterDark.xisf"), sha256: SHA, classification: { kind: "dark", master: null }, state: "offered", offeredAt: "2026-12-01T00:00:00Z", decidedAt: null, capturedOn: "2026-11-01" },
      hidden: false,
      ageDays: 40,
      old: false,
      ...over,
    })

    it("lists them apart from Results", async () => {
      host({ project_processing_masters_list: () => [listing()] })
      renderOutput()
      const masters = await screen.findByRole("table", { name: m.project_output_masters() })
      expect(within(masters).getByRole("rowheader", { name: "masterDark.xisf" })).toBeInTheDocument()
      const results = screen.getByRole("table", { name: m.project_output_of({ name: "Cygnus HOO" }) })
      expect(within(results).queryByText("masterDark.xisf")).toBeNull()
    })

    it("shows a master found after mount, without remounting", async () => {
      let found = false
      host({ project_processing_masters_list: () => (found ? [listing()] : []) })
      renderOutput()
      expect(await screen.findByText(m.project_output_masters_empty())).toBeInTheDocument()
      found = true
      expect(await screen.findByRole("rowheader", { name: "masterDark.xisf" }, { timeout: 4000 })).toBeInTheDocument()
    })

    it("refreshes the masters when Rescan finishes", async () => {
      const user = userEvent.setup()
      let found = false
      const { sent } = host({ project_processing_masters_list: () => (found ? [listing()] : []), project_output_rescan: () => { found = true; return [] } })
      renderOutput()
      expect(await screen.findByText(m.project_output_masters_empty())).toBeInTheDocument()
      await user.click((await screen.findAllByRole("button", { name: m.common_more() })).at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: m.output_rescan() }))
      await waitFor(() => expect(sent("project_output_rescan")).toHaveLength(1))
      // Under the 1 s poll: only the Rescan's own refresh can show it this fast.
      expect(await screen.findByRole("rowheader", { name: "masterDark.xisf" }, { timeout: 400 })).toBeInTheDocument()
    })

    it("shows a failed read as an error, not as an empty list", async () => {
      host({ project_processing_masters_list: () => Promise.reject(refusal("not_found")) })
      renderOutput()
      await screen.findByRole("rowheader", { name: "a.fit" })
      expect(await screen.findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
      expect(screen.queryByText(m.project_output_masters_empty())).toBeNull()
    })

    it("says so when nothing was found", async () => {
      host({ project_processing_masters_list: () => [] })
      renderOutput()
      expect(await screen.findByText(m.project_output_masters_empty())).toBeInTheDocument()
    })

    it("hides an offer against its digest, and offers it again", async () => {
      const user = userEvent.setup()
      let hidden = false
      const { sent } = host({
        project_processing_masters_list: () => [listing({ hidden })],
        project_dismiss_processing_master: () => {
          hidden = true
          return listing({ hidden }).offer
        },
        project_restore_processing_master: () => {
          hidden = false
          return listing().offer
        },
      })
      renderOutput()
      await user.click(await screen.findByRole("button", { name: m.project_output_hide_offer() }))
      await waitFor(() => expect(sent("project_dismiss_processing_master")).toHaveLength(1))
      expect(sent("project_dismiss_processing_master")[0]!.args).toEqual({ offerId: "o1", expectedSha256: SHA })
      await user.click(await screen.findByRole("button", { name: m.project_output_offer_again() }))
      await waitFor(() => expect(sent("project_restore_processing_master")).toHaveLength(1))
      expect(sent("project_restore_processing_master")[0]!.args).toEqual({ offerId: "o1", expectedSha256: SHA })
    })

    describe("Add to calibration library", () => {
      const calibrationLocation = { location: { id: "loc-cal", name: "cal place", path: path("/cal"), role: "calibration", lifecycle: "active", availability: "available" }, failure: null }
      const reviewed = { id: "r1", revision: 3, state: "open", source: { relativePath: path("masterDark.xisf"), fingerprint: null, sha256: SHA }, destination: { locationId: "loc-cal", relativePath: path("masterDark.xisf") } }
      const completed = { id: "op2", reviewId: "r1", state: "completed", phase: "registered", error: null, masterId: "m1" }
      const ownCopy = { code: "own_copy", identity: "op1", scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }
      const open = async (user: ReturnType<typeof userEvent.setup>) => {
        await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.project_output_adopt()}`) }))
        const dialog = await screen.findByRole("dialog")
        await user.click(await within(dialog).findByRole("button", { name: m.verb_review() }))
        await within(dialog).findByText(m.calibration_adopt_summary({ destination: "masterDark.xisf", sha256: SHA }))
        return dialog
      }

      it("reviews the offer by its id and digest, adopts that review, and lists the offer as adopted", async () => {
        const user = userEvent.setup()
        let state: "offered" | "adopted" = "offered"
        const { sent } = host({
          library_list_locations: () => [calibrationLocation],
          project_processing_masters_list: () => [listing({ offer: { ...listing().offer, state } })],
          calibration_review_adoption: () => reviewed,
          calibration_adopt: () => {
            state = "adopted"
            return completed
          },
        })
        renderOutput()
        const dialog = await open(user)
        expect(sent("calibration_review_adoption")[0]!.args).toEqual({ source: { offerId: "o1", expectedSha256: SHA }, destination: { locationId: "loc-cal", relativePath: path("masterDark.xisf") } })
        await user.click(within(dialog).getByRole("button", { name: m.project_output_adopt() }))
        await waitFor(() => expect(sent("calibration_adopt")[0]!.args).toEqual({ reviewId: "r1", expectedRevision: 3 }))
        const masters = await screen.findByRole("table", { name: m.project_output_masters() })
        await waitFor(() => expect(within(masters).getByText(m.status_adopted())).toBeInTheDocument())
        expect(within(masters).queryByRole("button", { name: new RegExp(`^${m.project_output_adopt()}`) })).toBeNull()
      })

      it("offers Move to Trash on its own copy, then reviews and adopts again", async () => {
        const user = userEvent.setup()
        let adoptions = 0
        const { sent } = host({
          library_list_locations: () => [calibrationLocation],
          project_processing_masters_list: () => [listing()],
          calibration_review_adoption: () => reviewed,
          calibration_adopt: () => (++adoptions === 1 ? Promise.reject(ownCopy) : completed),
          calibration_review_own_copy_trash: () => ({ operationId: "op1", path: path("/cal/masterDark.xisf"), sizeBytes: 2048, sha256: SHA, support: "supported", digest: "d1" }),
          calibration_trash_own_copy: () => ({ path: path("/cal/masterDark.xisf"), result: { outcome: "moved" } }),
        })
        renderOutput()
        const dialog = await open(user)
        await user.click(within(dialog).getByRole("button", { name: m.project_output_adopt() }))
        expect(await within(dialog).findByText(m.calibration_own_copy())).toBeInTheDocument()
        const trash = await within(dialog).findByRole("button", { name: new RegExp(`^${m.common_move_to_trash()}`) })
        await waitFor(() => expect(trash).not.toBeDisabled())
        await user.click(trash)
        await user.click(screen.getAllByRole("button", { name: m.common_move_to_trash() }).at(-1)!)
        await waitFor(() => expect(sent("calibration_adopt")).toHaveLength(2))
        expect(sent("calibration_trash_own_copy")).toHaveLength(1)
        expect(sent("calibration_review_adoption")).toHaveLength(2)
      })

      it("is not offered on an adopted master, and is blocked on a closed Project", async () => {
        host({ project_processing_masters_list: () => [listing({ offer: { ...listing().offer, state: "adopted" } })] })
        renderOutput()
        const masters = await screen.findByRole("table", { name: m.project_output_masters() })
        expect(within(masters).getByText(m.status_adopted())).toBeInTheDocument()
        expect(within(masters).queryByRole("button", { name: new RegExp(`^${m.project_output_adopt()}`) })).toBeNull()
        cleanup()
        host({
          project_list: () => [{ ...summary, lifecycle: "closed" }],
          project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, lifecycle: "closed" } }),
          project_processing_masters_list: () => [listing()],
        })
        renderOutput()
        expect(await screen.findByRole("button", { name: new RegExp(`^${m.project_output_adopt()}`) })).toHaveAttribute("aria-disabled", "true")
      })
    })

    it.each(["closed", "archived"] as const)("refuses Hide and Offer again on a %s Project, naming why, and writes nothing", async (lifecycle) => {
      const user = userEvent.setup()
      const { sent } = host({
        project_list: () => [{ ...summary, lifecycle }],
        project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, lifecycle } }),
        project_processing_masters_list: () => [listing(), listing({ hidden: true, offer: { ...listing().offer, id: "o2", path: path("masterBias.xisf"), classification: { kind: "bias", master: null } } })],
      })
      renderOutput()
      const hide = await screen.findByRole("button", { name: m.project_output_hide_offer() })
      const again = await screen.findByRole("button", { name: m.project_output_offer_again() })
      expect(hide).toHaveAttribute("aria-disabled", "true")
      expect(again).toHaveAttribute("aria-disabled", "true")
      const why = lifecycle === "closed" ? m.project_closed() : m.status_archived()
      expect(hide).toHaveAccessibleDescription(`${m.actions_blocked({ action: m.project_output_hide_offer() })} · ${why}`)
      expect(again).toHaveAccessibleDescription(`${m.actions_blocked({ action: m.project_output_offer_again() })} · ${why}`)
      await user.click(hide)
      await user.click(again)
      expect(sent("project_dismiss_processing_master")).toHaveLength(0)
      expect(sent("project_restore_processing_master")).toHaveLength(0)
    })
  })
})
