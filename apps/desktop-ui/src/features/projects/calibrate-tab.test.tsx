/**
 * The Project's Calibrate step over a mocked library host (068 CAL-FR-02/03/05,
 * J23 S1-S3): the read-only diagram of what each light set gets, read from
 * each held session's stored pins, beside the calibration files per source.
 */
// West of UTC, so a date-only value shifted to an instant reads as the day before (068 CAL-FR-14).
process.env.TZ = "America/Los_Angeles"
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, within } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectInputs_Serialize, ProjectSummary, SessionAdmission_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { formatDate, formatNight } from "@/lib/format"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { resetApplyRuns } from "./apply-run"
import { ProjectPage } from "./project-page"

const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const S2 = "44444444-4444-4444-4444-444444444444"
const G1 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000

const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

function inputs(profileId: string | null): ProjectInputs_Serialize {
  return {
    desired: {
      projectId: P,
      revision: 4,
      lifecycle: "open",
      settings: { mode: "copies", keywords: null, profileId, parent: path("/p") },
      groups: [{ id: G1, rigId: "rig", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: ["t"] }],
      sessions: [{ sessionId: S1, groupId: G1, placement: "framing", targetId: "t", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } }],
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
}


const preview: ApplyPreview_Serialize = { projectId: P, desiredRevision: 4, appliedGeneration: 1, basisDigest: "d", projectFolder: path("/p/Cygnus HOO"), mode: "copies", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: { [S1]: "dark", [S2]: "dark" }, blockers: [] }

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
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "library_list_locations":
      case "library_list_operations":
      case "project_previous_items":
      case "prepare_profiles":
        return []
      case "project_list":
        return [summary]
      case "project_inputs":
        return inputs(null)
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_apply_preview":
        return preview
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command), commands: () => [...new Set(calls.map((c) => c.command))].sort() }
}

function renderView(search = "stage=calibrate") {
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}?${search}`] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  const client = createQueryClient()
  render(<AppRoot router={createShellRouter(history, pages)} client={client} />)
  return client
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
  resetApplyRuns()
  act(() => setLocale("en-GB"))
})


const target = { captured: "2026-09-16T21:00:00Z", files: [], evaluation: { verdict: "compatible", criteria: [], evidence: [] } }
function admission(): SessionAdmission_Serialize {
  return {
    intake: {} as SessionAdmission_Serialize["intake"],
    calibration: {
      sessionId: S1,
      generation: 1,
      matchingPending: false,
      dark: { state: "pinned", origin: "automatic", target: { ...target, input: { form: "master", masterId: "mst", revision: 3 } } },
      flat: { state: "unresolved" },
      bias: { state: "declined", origin: "user" },
    } as unknown as SessionAdmission_Serialize["calibration"],
    health: { dark: "intact", flat: "intact", bias: "intact" },
    offline: [],
    blockers: [],
  }
}

const planned: ApplyPreview_Serialize = {
  ...preview,
  entries: [{ path: path("/p/Cygnus HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits"), source: { source: "light", captureKey: "c1", assetId: "a1" }, placement: { kind: "symlink" }, sizeBytes: 10 }] as unknown as ApplyPreview_Serialize["entries"],
}

function withCapture(): ProjectInputs_Serialize {
  const i = inputs(null)
  i.desired.captures = [{ captureKey: "c1", sessionId: S1, copies: [], inclusion: { state: "included", basis: "default" }, qualityWhenAdded: "unknown" }] as unknown as ProjectInputs_Serialize["desired"]["captures"]
  return i
}

describe("Calibrate step", { timeout: TEST_MS }, () => {
  it("sends no write: every command it sends is a read", async () => {
    const { commands } = host({ project_apply_preview: () => planned, project_inputs: () => withCapture(), pix_session_intake: () => admission() })
    renderView()
    expect(await screen.findByText(formatNight("2026-09-18", true))).toBeInTheDocument()
    expect(await screen.findByText(m.calibrate_master_dated({ date: formatDate("2026-09-16T21:00:00Z"), revision: 3 }))).toBeInTheDocument()
    // The step assigns nothing (068 CAL-FR-02): no project, calibration or pix command carries a write verb (the app-update check is shell chrome).
    const writes = /(^|_)(apply|assign|reassign|unassign|pin|confirm|decline|hide|restore|trash|import|save|create|update|delete|remove|start|run|add|move|rename|dismiss|write|close|reopen|archive|resolve|accept|reject|replace|edit|adopt|keep|choose|pick)(_|$)/
    // A preview names the write it previews but changes nothing.
    expect(commands().filter((command) => /^(calibration|pix|project)_/.test(command) && !command.endsWith("_preview") && writes.test(command))).toEqual([])
    expect(commands()).toEqual(expect.arrayContaining(["pix_session_intake", "project_apply_preview"]))
  })

  it("shows what each light set gets, from the session's stored pins", async () => {
    const { sent } = host({ project_apply_preview: () => planned, project_inputs: () => withCapture(), pix_session_intake: () => admission() })
    renderView()
    expect(await screen.findByRole("heading", { name: m.calibrate_diagram_title() })).toBeInTheDocument()
    expect(await screen.findByText(formatNight("2026-09-18", true))).toBeInTheDocument()
    // The master is named by its capture date, not only its revision (068 CAL-FR-05).
    expect(await screen.findByText(m.calibrate_master_dated({ date: formatDate("2026-09-16T21:00:00Z"), revision: 3 }))).toBeInTheDocument()
    expect(screen.getByText(m.calibration_no_bias())).toBeInTheDocument()
    expect(sent("pix_session_intake")).toEqual([{ command: "pix_session_intake", args: { sessionId: S1 } }])
  })

  it("reads a pinned master on an offline drive as Offline through intake, with no Retry", async () => {
    host({ project_apply_preview: () => planned, project_inputs: () => withCapture(), pix_session_intake: () => ({ ...admission(), offline: ["dark"] }) })
    renderView()
    expect(await screen.findByText(formatNight("2026-09-18", true))).toBeInTheDocument()
    expect(await screen.findAllByText(m.status_offline())).toHaveLength(1)
    expect(screen.queryByText(m.calibration_pin_read_failed())).not.toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
  })

  it("reads a pinned master on an online drive as pinned, not Offline", async () => {
    host({ project_apply_preview: () => planned, project_inputs: () => withCapture(), pix_session_intake: () => admission() })
    renderView()
    expect(await screen.findByText(formatNight("2026-09-18", true))).toBeInTheDocument()
    expect(await screen.findByText(m.calibrate_master_dated({ date: formatDate("2026-09-16T21:00:00Z"), revision: 3 }))).toBeInTheDocument()
    expect(screen.queryByText(m.status_offline())).not.toBeInTheDocument()
  })

  it("reads a session whose pins could not be read as a read failure, never as Waiting or Offline", async () => {
    host({
      project_apply_preview: () => planned,
      project_inputs: () => withCapture(),
      pix_session_intake: () => {
        throw { code: "persistence_failure", retry: "none", identity: S1, scope: null, currentRevision: null, successors: [], window: null, correction: null, field: null }
      },
    })
    renderView()
    expect(await screen.findByText(formatNight("2026-09-18", true))).toBeInTheDocument()
    expect(await screen.findAllByText(m.calibration_pin_read_failed())).toHaveLength(3)
    expect(screen.queryByText(m.calibration_choice_waiting())).not.toBeInTheDocument()
    expect(screen.queryByText(m.status_offline())).not.toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
  })

  it("reads cached pins as a read failure once a later pin read fails, never as still pinned", async () => {
    let fail = false
    host({
      project_apply_preview: () => planned,
      project_inputs: () => withCapture(),
      pix_session_intake: () => {
        if (fail) throw { code: "persistence_failure", retry: "none", identity: S1, scope: null, currentRevision: null, successors: [], window: null, correction: null, field: null }
        return admission()
      },
    })
    const client = renderView()
    const master = m.calibrate_master_dated({ date: formatDate("2026-09-16T21:00:00Z"), revision: 3 })
    expect(await screen.findByText(master)).toBeInTheDocument()
    fail = true
    await act(() => client.refetchQueries())
    expect(await screen.findAllByText(m.calibration_pin_read_failed())).toHaveLength(3)
    expect(screen.queryByText(master)).not.toBeInTheDocument()
  })

  it("names what the check counts: the master version, and the files the View gets", async () => {
    const master = { path: path("/p/Cygnus HOO/View/Darks/300s/d.xisf"), source: { source: "master", kind: "dark", masterId: "mst", revision: 2 }, placement: { kind: "symlink" }, sizeBytes: 10 }
    const withMaster: ApplyPreview_Serialize = { ...planned, entries: [...planned.entries, master, master, master] as unknown as ApplyPreview_Serialize["entries"] }
    host({ project_apply_preview: () => withMaster, project_inputs: () => withCapture(), pix_session_intake: () => admission() })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibrate_check_title() })
    const headers = within(table).getAllByRole("columnheader").map((h) => h.textContent)
    expect(headers).toEqual(expect.arrayContaining([m.calibrate_col_master_version(), m.calibrate_col_view_files()]))
    expect(headers).not.toContain(m.view_entries())
    const row = within(table).getByRole("rowheader", { name: m.calibration_kind_dark() }).closest("tr")!
    expect(within(row).getByText(m.calibrate_master())).toBeInTheDocument()
    expect(within(row).getByText("2")).toBeInTheDocument()
    expect(within(row).getByText("3")).toBeInTheDocument()
    expect(within(table).queryByText(m.calibrate_master_revision({ revision: 2 }))).not.toBeInTheDocument()
  })

  it("warns in the check when included lights pin two dark versions under a refused layout", async () => {
    const i = withCapture()
    i.desired.sessions = [i.desired.sessions[0]!, { ...i.desired.sessions[0]!, sessionId: S2 }]
    i.desired.captures = [...i.desired.captures, { ...i.desired.captures[0]!, captureKey: "c2", sessionId: S2 }]
    const keyed = (id: string) => ({ detail: { summary: { session: { id, key: `capture-v1|type=light|night=2026-09-18|filter=${id === S1 ? "Ha" : "OIII"}|exposure_s=300` } } } })
    const darkAt = (revision: number): SessionAdmission_Serialize => {
      const base = admission()
      return { ...base, calibration: { ...base.calibration, dark: { state: "pinned", origin: "automatic", target: { ...target, input: { form: "master", masterId: "mst", revision } } } } as unknown as SessionAdmission_Serialize["calibration"] }
    }
    host({
      project_apply_preview: () => ({ ...planned, entries: [] }),
      project_inputs: () => i,
      library_session: (a: Record<string, unknown>) => keyed(String(a.sessionId)),
      pix_session_intake: (a: Record<string, unknown>) => darkAt(String(a.sessionId) === S1 ? 3 : 4),
    })
    renderView()
    const check = (await screen.findByRole("heading", { name: new RegExp(`^${m.calibrate_check_title()}`) })).closest("section")!
    const label = await within(check).findByRole("button", { name: m.calibration_diagram_mixed_darks() })
    const notice = label.closest("[data-mixed-darks]") as HTMLElement
    expect(notice.querySelector("svg")).not.toBeNull()
    expect(notice.className).toContain("warning")
    // Keyboard focus opens the card: each dark version and the sessions that pin it.
    act(() => label.focus())
    const card = await screen.findByLabelText(m.calibration_diagram_mixed_darks(), { selector: "[data-slot=hover-card-content]" })
    const items = within(card).getAllByRole("listitem")
    expect(items.map((li) => li.textContent)).toEqual([expect.stringContaining(m.calibrate_dark_revision({ revision: 3 })), expect.stringContaining(m.calibrate_dark_revision({ revision: 4 }))])
    expect(items[0]!.textContent).toMatch(/Ha/)
    expect(items[1]!.textContent).toMatch(/OIII/)
  })

  it("names a frozen master pin by its capture date, as the planned check does, on the calendar day the wire sends", async () => {
    const closed = { ...summary, lifecycle: "closed" as const }
    // The wire sends a master's capture date date-only; west of UTC it must not read as the day before.
    const settled = { dark: { state: "pinned", target: { ...target, captured: "2026-09-16", input: { form: "master", masterId: "mst", revision: 3 } } }, flat: { state: "declined" }, bias: { state: "declined" } }
    host({
      project_list: () => [closed],
      project_closed_snapshot: () => ({ projectId: P, takenAt: "2026-10-20T10:00:00Z", appliedGeneration: 1, basis: { mode: "symlinks", keywords: { group: "G", panel: "P" }, groups: [{ groupId: G1, sessions: [{ sessionId: S1, night: "2026-09-18", placement: "framing", targetId: "t", captures: [], calibration: settled }] }] }, goals: [] }),
    })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibrate_frozen_title() })
    expect(within(table).getByText(m.calibrate_master_dated({ date: "16 Sep 2026", revision: 3 }))).toBeInTheDocument()
  })

  it("names a frozen master pin with no capture date by its revision alone", async () => {
    const closed = { ...summary, lifecycle: "closed" as const }
    const settled = { dark: { state: "pinned", target: { ...target, captured: null, input: { form: "master", masterId: "mst", revision: 3 } } }, flat: { state: "declined" }, bias: { state: "declined" } }
    host({
      project_list: () => [closed],
      project_closed_snapshot: () => ({ projectId: P, takenAt: "2026-10-20T10:00:00Z", appliedGeneration: 1, basis: { mode: "symlinks", keywords: { group: "G", panel: "P" }, groups: [{ groupId: G1, sessions: [{ sessionId: S1, night: "2026-09-18", placement: "framing", targetId: "t", captures: [], calibration: settled }] }] }, goals: [] }),
    })
    renderView()
    const table = await screen.findByRole("table", { name: m.calibrate_frozen_title() })
    expect(within(table).getByText(m.calibrate_master_revision({ revision: 3 }))).toBeInTheDocument()
  })
})
