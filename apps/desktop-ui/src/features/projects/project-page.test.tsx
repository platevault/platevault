/**
 * The Project pages in the app window over a mocked library host: what the
 * user sees and what each write sends, for the reviewed Apply basis, every
 * way an Apply ends, View (previous) review, a missing pin, a Project left
 * Closing, a locked Project's Duplicate and Close without a destination.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { ArchiveProgress, ApplyPreview_Serialize, ApplyProgress, ApplyReport_Serialize, ApplyStatus_Serialize, NativePathWire, Project, ProjectInputs_Serialize, ProjectSummary, WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { statusMeta } from "@/components/app/status"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { formatDateTime, formatHours } from "@/lib/format"
import { createAppRouter, createShellRouter } from "@/routes"
import { resetApplyRuns, startApply } from "./apply-run"
import { resetCloseRuns } from "./close-run"
import { ProjectPage } from "./project-page"
import { ProjectsPage } from "./projects-page"
import { pathText } from "./words"
import { groupNameKeysDouble } from "./group-name.test-utils"
import { openWrapUp } from "./wrap-up.test-utils"
import { EFFECTIVE } from "@/test/plan-criteria"

const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const G1 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000

const summary = (lifecycle: ProjectSummary["lifecycle"] = "open"): ProjectSummary => ({ id: P, name: "Cygnus HOO", lifecycle, revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 })

const INPUTS: ProjectInputs_Serialize = {
  desired: {
    projectId: P,
    revision: 4,
    lifecycle: "open",
    settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") },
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

function preview(over: Partial<ApplyPreview_Serialize> = {}): ApplyPreview_Serialize {
  return { projectId: P, desiredRevision: 4, appliedGeneration: null, basisDigest: "digest-a", projectFolder: path("/p/Cygnus HOO"), mode: "symlinks", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [], ...over }
}

function report(over: Partial<ApplyReport_Serialize> = {}): ApplyReport_Serialize {
  return { projectId: P, operationId: "op", generation: 1, outcome: "applied", failures: [], foreign: [], leftovers: [], keptMissing: [], correctedValues: 0, patchedCopies: 0, footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, stop: null, ...over }
}

const OP = "44444444-4444-4444-4444-444444444444"

function progress(over: Partial<ApplyProgress> = {}): ApplyProgress {
  return { operationId: OP, projectId: P, phase: "building", startedAt: "2026-10-31T09:00:00Z", waiting: null, placed: 0, total: 0, ...over }
}

/** `project_apply`'s answer as it starts: Running with the operation id. */
const running = (over: Partial<ApplyProgress> = {}, cancelRequested = false): ApplyStatus_Serialize => ({ state: "running", progress: progress(over), cancelRequested })
const settled = (over: Partial<ApplyReport_Serialize> = {}): ApplyStatus_Serialize => ({ state: "settled", report: report({ operationId: OP, ...over }) })

/** The run's status reads poll once a second; a settled one is seen within a few. */
const POLLED = { timeout: 5_000 }

function status(over: Partial<WrapUpStatus> = {}): WrapUpStatus {
  return { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [], current: "clean_up", transitions: [], ...over }
}

const evidence = { path: path("/p/Cygnus HOO/View (previous)/notes.txt"), root: null, kind: { kind: "file" as const }, fingerprint: { identity: { volume: { filesystem: "apfs", stableId: null, fileIdsStable: true, case: "sensitive" as const, normalization: "sensitive" as const }, fileId: null }, sizeBytes: 1, modifiedNs: "0", contentSha256: null }, sha256: "ab" }

type Answer = (args: Record<string, unknown>) => unknown

/** The library host: `answers` by command, then quiet defaults; every call is recorded with its arguments. */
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
      case "archive_destinations":
      case "library_list_operations":
      case "prepare_profiles":
      case "project_previous_items":
        return []
      case "project_list":
        return [summary()]
      case "project_inputs":
        return INPUTS
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_group_name_keys":
        return groupNameKeysDouble(fields.names as string[])
      case "project_apply_preview":
        return preview()
      case "project_wrap_up_status":
        return status()
      default:
        return null
    }
  })
  return { calls, sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/projects", component: ProjectsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage }),
  ]
  const client = createQueryClient()
  render(<AppRoot router={createShellRouter(history, pages)} client={client} />)
  return { history, client }
}

const enabled = (name: string) => waitFor(() => expect(screen.getByRole("button", { name })).not.toHaveAttribute("aria-disabled", "true"))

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
  cleanup()
  clearMocks()
  resetApplyRuns()
  resetCloseRuns()
  act(() => setLocale("en-GB"))
})

describe("Offering matching sessions to a Project with none", { timeout: TEST_MS }, () => {
  const ready = { sessionId: S1, subjectId: "u", targetId: "t", rigId: "rig", basis: { groupingRevision: 1, calibrationGeneration: 1 }, blockers: [] } as unknown as ProjectInputs_Serialize["suggestions"][number]
  const empty = (suggestions: ProjectInputs_Serialize["suggestions"]) => () => ({ ...INPUTS, desired: { ...INPUTS.desired, sessions: [] }, suggestions })

  it("offers the ready matches in a notice and adds them in one click", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_inputs: empty([ready]), project_add_sessions: () => ({ ...INPUTS.desired, revision: 5 }) })
    renderAt(`/projects/${P}`)
    expect(await screen.findByText(m.project_offer_sessions())).toBeInTheDocument()
    await user.click(screen.getAllByRole("button", { name: m.project_add_suggested({ count: 1 }) })[0]!)
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
  })

  it("offers nothing when no match is ready", async () => {
    host({ project_inputs: empty([{ ...ready, blockers: [{ blocker: "not_ready" }] } as unknown as typeof ready]) })
    renderAt(`/projects/${P}`)
    await screen.findAllByText(m.project_suggestions())
    expect(screen.queryByText(m.project_offer_sessions())).toBeNull()
  })

  it("offers nothing once the Project holds a session", async () => {
    host({ project_inputs: () => ({ ...INPUTS, suggestions: [ready] }) })
    renderAt(`/projects/${P}`)
    await screen.findAllByText(m.project_suggestions())
    expect(screen.queryByText(m.project_offer_sessions())).toBeNull()
  })
})

describe("Projects list", { timeout: TEST_MS }, () => {
  it("shows the pending next step and count", async () => {
    host({ project_rows: () => [{ ...summary(), work: { pendingChanges: 3, next: { kind: "apply_changes", changes: 3 } } }] })
    renderAt("/projects")
    expect(await screen.findByText("Cygnus HOO")).toBeInTheDocument()
    expect(screen.getByText(m.projects_col_next_step())).toBeInTheDocument()
    expect(screen.getByText(m.domain_next_apply_changes({ count: 3 }))).toBeInTheDocument()
    // Scope the count to the project's row: the shell's notification bell also
    // shows "3" when an earlier test in a shuffled run left unread items behind.
    const row = screen.getByText("Cygnus HOO").closest("tr")
    if (!row) throw new Error("no row for the Project")
    expect(within(row).getByText("3")).toBeInTheDocument()
    expect(screen.getByText(m.project_pending_changes())).toBeInTheDocument()
  })

  it("words the Next step and pending changes of a closed row", async () => {
    const user = userEvent.setup()
    host({ project_rows: () => [{ ...summary("closed"), work: null }] })
    renderAt("/projects")
    // The State facet starts on Open; All shows the closed row.
    await user.click(await screen.findByRole("button", { name: m.filter_bar_facet_value({ label: m.projects_col_state(), value: statusMeta("project", "open").label }) }))
    await user.click(await screen.findByRole("menuitemradio", { name: m.filter_bar_all() }))
    const row = (await screen.findByText("Cygnus HOO")).closest("tr")
    if (!row) throw new Error("no row for the closed Project")
    expect(within(row).getAllByText(m.projects_none())).toHaveLength(2)
    expect(within(row).queryByText("0")).not.toBeInTheDocument()
  })
})

describe("Sessions groups", { timeout: TEST_MS }, () => {
  it("marks a group as a panel at once, without a confirm, and Undo unmarks it at the new revision with its original name (063 FR-029)", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_set_group_panel: (args) => ({ ...INPUTS.desired, revision: (args.expectedRevision as number) + 1 }) })
    renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "Rig · Framing 1" }) }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_group_mark_panel() }))
    expect(screen.queryByRole("alertdialog")).toBeNull()
    expect(await screen.findByText(m.project_group_marked_panel({ name: "Rig · Framing 1" }))).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.wrapup_undo() }))
    // The library renames a group it marks; the unmark restores the original name in the same revision-checked write.
    await waitFor(() =>
      expect(sent("project_set_group_panel").map((c) => [c.args.expectedRevision, c.args.panel, c.args.name])).toEqual([
        [4, true, null],
        [5, false, "Rig · Framing 1"],
      ]),
    )
  })

  it("Rename group: an empty name is marked on the Name field, Rename stays enabled, the refusal focuses the field and writes nothing (063 FR-046)", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "Rig · Framing 1" }) }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.project_group_rename()}`) }))
    const dialog = await screen.findByRole("dialog", { name: m.common_rename_title({ name: "Rig · Framing 1" }) })
    const name = within(dialog).getByRole("textbox", { name: new RegExp(m.newproject_field_name()) })
    await user.clear(name)
    const rename = within(dialog).getByRole("button", { name: m.project_group_rename() })
    expect(rename).not.toHaveAttribute("aria-disabled", "true")
    await user.click(rename)
    expect(name).toHaveAttribute("aria-invalid", "true")
    expect(name).toHaveAccessibleDescription(m.project_name_required())
    expect(name).toHaveFocus()
    expect(sent("project_rename_group")).toEqual([])
  })

  /**
   * Marks the group, then clicks Undo, whose unmark `inverse` answers; returns how often the inputs were read before the Undo.
   * The library is stateful: `project_inputs` reads what the writes stored, and `inverse` gets `applyUndo` to commit the unmark before it answers.
   */
  async function markThenUndo(inverse: (applyUndo: () => void) => unknown) {
    const user = userEvent.setup()
    let stored = INPUTS.desired
    const setPanel = (panel: boolean) => {
      const [group, ...rest] = stored.groups
      stored = { ...stored, revision: stored.revision + 1, groups: [{ ...group!, panel, name: panel ? "Panel 1" : "Rig · Framing 1" }, ...rest] }
    }
    const lib = host({
      project_inputs: () => ({ ...INPUTS, desired: stored }),
      project_set_group_panel: (args) => {
        if (args.panel === false) return inverse(() => setPanel(false))
        setPanel(true)
        return stored
      },
    })
    renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "Rig · Framing 1" }) }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_group_mark_panel() }))
    await screen.findByText(m.project_group_marked_panel({ name: "Rig · Framing 1" }))
    const before = lib.sent("project_inputs").length
    await user.click(screen.getByRole("button", { name: m.wrapup_undo() }))
    return { lib, before }
  }

  it("says why a refused Undo failed and re-reads the Project", async () => {
    const { lib, before } = await markThenUndo(() => {
      throw { code: "invalid_input", retry: "none", successors: [] }
    })
    expect(await screen.findByText(m.action_failure_invalid_input())).toBeInTheDocument()
    expect(lib.sent("project_inputs").length).toBeGreaterThan(before)
  })

  it("re-reads the Project when the Undo's reply is lost, and offers no Retry", async () => {
    // The unmark commits in the library; only its reply never comes back.
    const { lib, before } = await markThenUndo((applyUndo) => {
      applyUndo()
      throw "connection lost"
    })
    expect(await screen.findByText(m.action_undo_unconfirmed())).toBeInTheDocument()
    expect(lib.sent("project_inputs").length).toBeGreaterThan(before)
    // The re-read shows the unmarked group again, not the panel the page held before the Undo.
    expect((await screen.findAllByText("Rig · Framing 1")).length).toBeGreaterThan(0)
    expect(screen.queryByText("Panel 1")).toBeNull()
    expect(screen.queryByRole("button", { name: m.verb_retry() })).toBeNull()
    expect(screen.queryByText(m.action_failure_unreachable())).toBeNull()
  })
})

describe("Apply", { timeout: TEST_MS }, () => {
  it("sends exactly the reviewed revision, digest and ticked foreign files, then reports Applied", async () => {
    const user = userEvent.setup()
    const keep = path("notes/keep.txt")
    const { sent } = host({
      project_apply_preview: () => preview({ foreign: [{ path: keep, evidence }, { path: path("notes/leave.txt"), evidence }] }),
      project_apply: () => running(),
      project_apply_status: () => settled(),
    })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    const dialog = await screen.findByRole("dialog")
    await user.click(await within(dialog).findByRole("checkbox", { name: /keep\.txt/ }))
    await enabled(m.project_apply())
    await user.click(screen.getByRole("button", { name: m.project_apply() }))
    await waitFor(() => expect(sent("project_apply")).toHaveLength(1))
    expect(sent("project_apply")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [keep] })
    expect(await screen.findByText(m.view_apply_applied(), undefined, POLLED)).toBeInTheDocument()
    expect(sent("project_apply_status")[0]!.args).toEqual({ operationId: OP })
  })

  it("names the running Apply's phase from its durable status", async () => {
    const user = userEvent.setup()
    host({ project_apply: () => running({ phase: "new_installed" }), project_apply_status: () => running({ phase: "new_installed" }) })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    await enabled(m.project_apply())
    await user.click(screen.getByRole("button", { name: m.project_apply() }))
    expect(await screen.findByText(m.view_apply_phase_new_installed())).toBeInTheDocument()
  })

  it("names the foreign-transfer phase neutrally, never as files moved", async () => {
    const user = userEvent.setup()
    host({ project_apply: () => running({ phase: "foreign_transferred" }), project_apply_status: () => running({ phase: "foreign_transferred" }) })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    await enabled(m.project_apply())
    await user.click(screen.getByRole("button", { name: m.project_apply() }))
    expect(await screen.findByText(m.view_apply_phase_foreign_transferred())).toBeInTheDocument()
    expect(m.view_apply_phase_foreign_transferred()).not.toMatch(/moved/i)
  })

  it.each([
    ["every entry cloned", { frames: 18, bytes: 3_400_000_000, cloned: 18, linked: 0 }, ` ${m.view_footprint_cloned()}`],
    ["some entries cloned", { frames: 18, bytes: 3_400_000_000, cloned: 5, linked: 0 }, ` ${m.view_footprint_some_cloned({ count: 5, n: "5" })}`],
  ])("reads the settled footprint with clone outcome when %s", async (_case, footprint, suffix) => {
    const user = userEvent.setup()
    host({ project_apply: () => running(), project_apply_status: () => settled({ footprint }) })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    await enabled(m.project_apply())
    await user.click(screen.getByRole("button", { name: m.project_apply() }))
    const value = await screen.findByText(new RegExp(`${m.view_footprint_copied({ count: 18, n: "18" })}.*${suffix.trim().replace(/[()]/g, "\\$&")}$`), undefined, POLLED)
    expect(value).toBeInTheDocument()
  })

  it("lists a missing pin among the blockers and keeps Apply unavailable", async () => {
    host({ project_apply_preview: () => preview({ blockers: [{ blocker: "pin_drift", sessionId: S1, kind: "dark", path: null, health: "missing" }] }) })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    expect(await screen.findByText(m.project_pin_missing({ kind: m.calibration_kind_dark() }))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.project_apply() })).toHaveAttribute("aria-disabled", "true")
  })

  const ended: [string, () => unknown, string, string | null][] = [
    ["cancelled", () => settled({ outcome: "canceled", stop: { code: "canceled" } }), m.view_apply_canceled(), m.apply_stop_canceled()],
    ["failed", () => settled({ outcome: "failed", stop: { code: "originals_unverified", count: 2 } }), m.op_apply_failed(), m.apply_stop_originals_unverified({ count: 2 })],
    ["interrupted", () => settled({ outcome: "failed", stop: { code: "interrupted" } }), m.op_apply_failed(), m.apply_stop_interrupted()],
    ["stopped", (): ApplyStatus_Serialize => ({ state: "stopped", progress: progress(), error: null }), m.view_apply_unsettled(), null],
  ]
  for (const [name, answer, title, line] of ended)
    it(`shows a ${name} Apply as ${name}, never as applied`, async () => {
      host({ project_apply: () => running(), project_apply_status: answer })
      const { client } = renderAt(`/projects/${P}?stage=view`)
      await screen.findByText(m.project_view_settings())
      act(() => startApply(client, { projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [] }))
      expect(await screen.findByText(title, undefined, POLLED)).toBeInTheDocument()
      if (line) expect(screen.getByText(line)).toBeInTheDocument()
      expect(screen.queryByText(m.view_apply_applied())).toBeNull()
    })

  it("offers Retry on a failed Apply and re-sends the same request without the sheet", async () => {
    const user = userEvent.setup()
    let starts = 0
    const { sent } = host({
      project_apply: () => running(),
      project_apply_status: () => {
        starts += 1
        return settled({ outcome: "failed", stop: { code: "originals_unverified", count: 1 } })
      },
    })
    const { client } = renderAt(`/projects/${P}?stage=view`)
    await screen.findByText(m.project_view_settings())
    act(() => startApply(client, { projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [] }))
    await user.click(await screen.findByRole("button", { name: m.verb_retry() }, POLLED))
    await waitFor(() => expect(sent("project_apply")).toHaveLength(2))
    expect(sent("project_apply")[1]!.args.request).toEqual({ projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [] })
    expect(screen.queryByRole("dialog")).toBeNull()
    expect(starts).toBeGreaterThan(0)
  })

  /** Tick `keep`, Apply from the sheet and let the build fail; `after` is what the preview reads once the build ran. */
  async function failedApplyWithTick(after: ApplyPreview_Serialize) {
    const user = userEvent.setup()
    const keep = path("notes/keep.txt")
    let built = false
    const { sent } = host({
      project_apply_preview: () => (built ? after : preview({ foreign: [{ path: keep, evidence }] })),
      project_apply: () => {
        built = true
        return running()
      },
      project_apply_status: () => settled({ outcome: "failed", stop: { code: "originals_unverified", count: 1 } }),
    })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    const dialog = await screen.findByRole("dialog")
    await user.click(await within(dialog).findByRole("checkbox", { name: /keep\.txt/ }))
    await enabled(m.project_apply())
    await user.click(screen.getByRole("button", { name: m.project_apply() }))
    await waitFor(() => expect(sent("project_apply")).toHaveLength(1))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await user.click(await screen.findByRole("button", { name: m.verb_retry() }, POLLED))
    return { sent, keep }
  }

  it("retries in place a ticked file the build left as the user reviewed it", async () => {
    const keep = path("notes/keep.txt")
    const { sent } = await failedApplyWithTick(preview({ foreign: [{ path: keep, evidence }] }))
    await waitFor(() => expect(sent("project_apply")).toHaveLength(2))
    expect(sent("project_apply")[1]!.args.request).toEqual({ projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [keep] })
    expect(screen.queryByRole("dialog")).toBeNull()
  })

  it("asks for a fresh review, never a retry, when a ticked file changed since it was reviewed", async () => {
    const keep = path("notes/keep.txt")
    const { sent } = await failedApplyWithTick(preview({ foreign: [{ path: keep, evidence: { ...evidence, sha256: "cd" } }] }))
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    expect(sent("project_apply")).toHaveLength(1)
  })

  it("asks for a fresh review, never a stale retry, when the failed build moved the basis", async () => {
    const keep = path("notes/keep.txt")
    const { sent } = await failedApplyWithTick(preview({ basisDigest: "digest-b", foreign: [{ path: keep, evidence }] }))
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    expect(sent("project_apply")).toHaveLength(1)
  })

  it("shows an Apply that broke off on an error with its error, never as closed during Apply", async () => {
    const error = { code: "identity_conflict" as const, identity: P, scope: null, retry: "none" as const, currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }
    host({ project_apply: () => running(), project_apply_status: (): ApplyStatus_Serialize => ({ state: "stopped", progress: progress({ phase: "old_moved" }), error }) })
    const { client } = renderAt(`/projects/${P}?stage=view`)
    await screen.findByText(m.project_view_settings())
    act(() => startApply(client, { projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [] }))
    expect(await screen.findByText(m.view_apply_broke_off(), undefined, POLLED)).toBeInTheDocument()
    expect(screen.getByText(m.action_failure_identity_conflict())).toBeInTheDocument()
    expect(screen.queryByText(m.view_apply_unsettled())).toBeNull()
    expect(screen.queryByText(m.view_apply_applied())).toBeNull()
  })

  it("keeps following a running Apply when a status read fails, showing the failure beside Cancel", async () => {
    let reads = 0
    const { sent } = host({
      project_apply: () => running(),
      project_apply_status: () => {
        reads += 1
        if (reads === 1) throw { code: "persistence_failure", retry: "retry", successors: [] }
        return reads === 2 ? running() : settled()
      },
    })
    const { client } = renderAt(`/projects/${P}?stage=view`)
    await screen.findByText(m.project_view_settings())
    act(() => startApply(client, { projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [] }))
    expect(await screen.findByText(`${m.view_apply_status_unread()} PlateVault couldn't read this from the library.`, undefined, POLLED)).toBeInTheDocument()
    expect(screen.getByText(m.view_apply_running())).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.verb_cancel() })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: new RegExp(m.view_apply_review_again()) })).toBeNull()
    // The next read goes ahead; a successful one clears the failure.
    await waitFor(() => expect(sent("project_apply_status")).toHaveLength(2), POLLED)
    await waitFor(() => expect(screen.queryByText(`${m.view_apply_status_unread()} PlateVault couldn't read this from the library.`)).toBeNull())
    expect(await screen.findByText(m.view_apply_applied(), undefined, POLLED)).toBeInTheDocument()
  })

  it("shows the folder a tool holds and since when, and Cancel by the started id reads Cancelling until it settles cancelled", async () => {
    const user = userEvent.setup()
    const view = path("/p/Cygnus HOO/View")
    const since = "2026-10-31T09:01:00Z"
    let canceled = false
    const { sent } = host({
      project_apply: () => running({ phase: "build_verified", waiting: { held: view, holder: null, since } }),
      project_apply_status: () => (canceled ? settled({ outcome: "canceled", stop: { code: "canceled" } }) : running({ phase: "build_verified", waiting: { held: view, holder: null, since } }, false)),
      project_apply_cancel: () => {
        canceled = true
        return running({ phase: "build_verified", waiting: { held: view, holder: null, since } }, true)
      },
    })
    const { client } = renderAt(`/projects/${P}?stage=view`)
    await screen.findByText(m.project_view_settings())
    act(() => startApply(client, { projectId: P, desiredRevision: 4, basisDigest: "digest-a", ticked: [] }))
    expect(await screen.findByText(m.project_apply_waiting({ time: formatDateTime(since), path: pathText(view) }))).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(sent("project_apply_cancel")).toHaveLength(1))
    expect(sent("project_apply_cancel")[0]!.args).toEqual({ operationId: OP })
    expect((await screen.findAllByText(m.view_apply_canceling())).length).toBeGreaterThan(0)
    expect(screen.queryByText(m.view_apply_canceled())).toBeNull()
    expect(await screen.findByText(m.view_apply_canceled(), undefined, POLLED)).toBeInTheDocument()
    expect(screen.queryByText(m.view_apply_applied())).toBeNull()
    // The run was followed by its id alone: the sheet's read was never polled for it.
    expect(sent("project_apply_preview")).toHaveLength(0)
  })

  it("shows a refused Apply as a refusal and re-reads the Project", async () => {
    const { sent } = host({
      project_apply: () => {
        throw { code: "conflict", retry: "review", successors: [] }
      },
    })
    const { client } = renderAt(`/projects/${P}?stage=view`)
    await screen.findByText(m.project_view_settings())
    const before = sent("project_inputs").length
    act(() => startApply(client, { projectId: P, desiredRevision: 4, basisDigest: "stale", ticked: [] }))
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(screen.getByText("Apply didn't start")).toBeInTheDocument()
    expect(screen.queryByText(/Apply blocked/)).toBeNull()
    expect(screen.getAllByRole("button", { name: new RegExp(m.view_apply_review_again()) })).toHaveLength(1)
    expect(screen.queryByText(m.view_apply_applied())).toBeNull()
    await waitFor(() => expect(sent("project_inputs").length).toBeGreaterThan(before))
  })
})

describe("View (previous)", { timeout: TEST_MS }, () => {
  it("keeps, moves and trashes a leftover, each as the library's review", async () => {
    const user = userEvent.setup()
    const item = { path: path("View (previous)/notes.txt"), reason: "unticked_file" as const, evidence, review: "pending" as const }
    const { sent } = host({ project_previous_items: () => [item] })
    renderAt(`/projects/${P}?stage=view`)
    const menu = async () => user.click(await screen.findByRole("button", { name: m.actions_for({ name: "View (previous)/notes.txt" }) }))
    await menu()
    await user.click(await screen.findByRole("menuitem", { name: m.status_keep() }))
    await menu()
    await user.click(await screen.findByRole("menuitem", { name: m.project_previous_move() }))
    await menu()
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(m.common_move_to_trash()) }))
    const confirm = await screen.findByRole("alertdialog")
    await user.click(within(confirm).getByRole("button", { name: m.common_move_to_trash() }))
    await waitFor(() => expect(sent("project_review_previous_item").map((c) => c.args.resolution)).toEqual(["kept", "moved", "trashed"]))
  })
})

const archiveProgress: ArchiveProgress = {
  storageOperationId: "archive-op",
  projectId: P,
  settled: false,
  moves: [
    { seq: 1, sessionId: S1, file: { assetId: "asset", from: path("light.fit"), to: path("archive/light.fit"), sizeBytes: 1 }, repointed: false, outcome: "archived", reason: null, phase: "settled", itemRevision: 5, destinationVerified: true, references: [], retryable: false },
    { seq: 2, sessionId: S1, file: { assetId: "asset-2", from: path("light-2.fit"), to: path("archive/light-2.fit"), sizeBytes: 1 }, repointed: false, outcome: null, reason: null, phase: "writing", itemRevision: 2, destinationVerified: false, references: [], retryable: false },
  ],
  repointedLinks: [],
  expectedReclaimBytes: 2,
  trashedBytes: 1,
  observedReclaimBytes: null,
}

describe("Wrap up", { timeout: TEST_MS }, () => {
  const recorded = (step: "clean_up" | "trash" | "archive") => ({ step, outcome: "finished" as const, operationId: null, recordedAt: "2026-10-29T10:00:00Z" })

  it("holds Archive without an archive destination, naming where to add one", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_wrap_up_status: () => status({ records: [recorded("clean_up"), recorded("trash")], current: "archive" }) })
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await waitFor(() => expect(sent("library_list_locations").length).toBeGreaterThan(0))
    const archive = within(dialog).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await waitFor(() => expect(archive).toHaveAccessibleDescription(`${m.actions_blocked({ action: m.projects_wrap_up_archive_and_close() })} · ${m.wrapup_no_archive_location()}`))
    expect(archive).toHaveAttribute("aria-disabled", "true")
    await user.click(archive)
    expect(sent("project_close")).toHaveLength(0)
  })

  it("polls durable archive status every two seconds until it stops", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    try {
      let releaseFirstStatus: (() => void) | undefined
      let statusReads = 0
      const { sent } = host({
        project_list: () => [summary("closing")],
        project_wrap_up_status: () => status({ lifecycle: "closing", blocker: { blocker: "not_open", lifecycle: "closing" }, records: [recorded("clean_up"), recorded("trash"), recorded("archive")], current: null }),
        project_close_status: () => {
          statusReads += 1
          if (statusReads === 1) return new Promise((resolve) => { releaseFirstStatus = () => resolve({ state: "running", progress: archiveProgress }) })
          return statusReads === 2 ? { state: "running", progress: archiveProgress } : { state: "stopped", progress: archiveProgress }
        },
      })
      renderAt(`/projects/${P}`)
      await waitFor(() => expect(sent("project_close_status")).toHaveLength(1))
      // Check halfway between polls: shouldAdvanceTime also moves the clock with real time,
      // so margins stay far wider than that drift.
      await act(async () => {
        releaseFirstStatus?.()
        await Promise.resolve()
        await vi.advanceTimersByTimeAsync(1000)
      })
      expect(sent("project_close_status")).toHaveLength(1)
      await act(() => vi.advanceTimersByTimeAsync(2000))
      expect(sent("project_close_status")).toHaveLength(2)
      // The third poll answers stopped; its settle refresh reads once more, then polling ends.
      await act(() => vi.advanceTimersByTimeAsync(2000))
      expect(sent("project_close_status")).toHaveLength(4)
      await act(() => vi.advanceTimersByTimeAsync(4000))
      expect(sent("project_close_status")).toHaveLength(4)
    } finally {
      vi.useRealTimers()
    }
  })
  it("refreshes project reads when durable archive status settles", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    try {
      let lifecycle: ProjectSummary["lifecycle"] = "closing"
      let closeStatusReads = 0
      const { sent } = host({
        project_list: () => [summary(lifecycle)],
        project_wrap_up_status: () => status({ lifecycle, blocker: { blocker: "not_open", lifecycle }, records: [recorded("clean_up"), recorded("trash"), recorded("archive")], current: null }),
        project_close_status: () => {
          closeStatusReads += 1
          if (closeStatusReads > 1) lifecycle = "archived"
          return closeStatusReads === 1 ? { state: "running", progress: archiveProgress } : { state: "settled", report: { ...archiveProgress, settled: true } }
        },
      })
      renderAt(`/projects/${P}`)

      expect(await screen.findByText(m.wrapup_closing())).toBeInTheDocument()
      await act(() => vi.advanceTimersByTimeAsync(2000))
      expect(await screen.findByText(m.status_archived())).toBeInTheDocument()
      expect(sent("project_wrap_up_status").length).toBeGreaterThan(1)
      expect(sent("project_list").length).toBeGreaterThan(1)
      expect(screen.queryByRole("button", { name: m.wrapup_stop_archive() })).not.toBeInTheDocument()
      expect(screen.queryByText(m.wrapup_closing_state())).not.toBeInTheDocument()
    } finally {
      vi.useRealTimers()
    }
  })
  it("reads durable file progress while Closing and offers Stop", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_list: () => [summary("closing")],
      project_wrap_up_status: () => status({ lifecycle: "closing", blocker: { blocker: "not_open", lifecycle: "closing" }, records: [recorded("clean_up"), recorded("trash"), recorded("archive")], current: null }),
      project_close_status: () => ({ state: "running", progress: archiveProgress }),
    })
    renderAt(`/projects/${P}`)

    expect(await screen.findByText(m.wrapup_closing())).toBeInTheDocument()
    expect(await screen.findByText(m.operation_progress_count({ done: "1", total: "2", unit: m.op_unit_files() }))).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.wrapup_stop_archive() }))
    await waitFor(() => expect(sent("project_close_stop")).toHaveLength(1))
  })
  it("reads a Project left Closing as Closing, with Stop", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_list: () => [summary("closing")],
      project_wrap_up_status: () => status({ lifecycle: "closing", blocker: { blocker: "not_open", lifecycle: "closing" }, records: [recorded("clean_up"), recorded("trash"), recorded("archive")], current: null }),
    })
    renderAt(`/projects/${P}`)
    expect(await screen.findByText(m.wrapup_closing_state())).toBeInTheDocument()
    // The notice sits above the tabs; the Sessions tab settling remounts it, so click the Stop on screen now.
    await screen.findByRole("tab", { name: new RegExp(m.project_tab_sessions()) })
    await waitFor(() => expect(screen.queryByLabelText(m.common_loading())).toBeNull())
    await user.click(screen.getByRole("button", { name: m.wrapup_stop_archive() }))
    await waitFor(() => expect(sent("project_close_stop")).toHaveLength(1))
  })
})
describe("Project tabs by keyboard", { timeout: TEST_MS }, () => {
  it.each([["calibrate", 1], ["view", 2], ["output", 3]] as const)("keeps one Tab stop on the selected tab after → Enter to %s", async (_id, steps) => {
    const user = userEvent.setup()
    host({})
    renderAt(`/projects/${P}`)
    await screen.findByRole("tab", { name: new RegExp(m.project_tab_sessions()) })
    await waitFor(() => expect(screen.queryByLabelText(m.common_loading())).toBeNull())
    act(() => screen.getByRole("tab", { name: new RegExp(m.project_tab_sessions()) }).focus())
    for (let i = 0; i < steps; i++) await user.keyboard("{ArrowRight}")
    await user.keyboard("{Enter}")
    // The focus move runs a frame after the switch; the selected tab then holds the only Tab stop and the focus.
    await waitFor(() => expect(screen.getByRole("tab", { selected: true })).toHaveFocus())
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("tabindex"))).toEqual(screen.getAllByRole("tab").map((_, i) => (i === steps ? "0" : "-1")))
  })
})
describe("Output", { timeout: TEST_MS }, () => {
  it("reads the catalog listing on open and keeps Rescan explicit", async () => {
    const user = userEvent.setup()
    const observation = {
      path: path("final.fit"), kind: null, channel: null, panelGroupId: null, state: "settled",
      sizeBytes: 7, fingerprint: null, sha256: null, origin: "observed",
    }
    const { sent } = host({ project_output_list: () => [observation], project_output_rescan: () => [observation] })
    renderAt(`/projects/${P}?stage=output`)
    expect(await screen.findByRole("rowheader", { name: "final.fit" })).toBeInTheDocument()
    expect(sent("project_output_list")).toHaveLength(1)
    expect(sent("project_output_rescan")).toHaveLength(0)

    await user.click(within(screen.getByRole("rowheader", { name: "final.fit" }).closest('[data-slot="box"]')!).getByRole("button", { name: m.common_more() }))
    await user.click(await screen.findByRole("menuitem", { name: m.output_rescan() }))
    await waitFor(() => expect(sent("project_output_rescan")).toHaveLength(1))
  })
})

describe("A locked Project", { timeout: TEST_MS }, () => {
  it("offers no Apply, says it closed, and duplicates on the current pins", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_list: () => [summary("closed"), { ...summary(), id: "copy", name: "Cygnus HOO (copy)" }],
      project_closed_snapshot: () => ({ projectId: P, takenAt: "2026-10-20T10:00:00Z", appliedGeneration: 1, basis: { mode: "symlinks", keywords: { group: "G", panel: "P" }, groups: [] }, goals: [] }),
      project_duplicate: () => ({ id: "copy", name: "Cygnus HOO (copy)" }),
    })
    renderAt(`/projects/${P}?duplicate=open`)
    const dialog = await screen.findByRole("dialog", { name: m.common_duplicate_title({ name: "Cygnus HOO" }) })
    expect(screen.queryByRole("button", { name: m.project_apply() })).toBeNull()
    await enabled(m.project_duplicate())
    await user.click(within(dialog).getByRole("button", { name: m.project_duplicate() }))
    await waitFor(() => expect(sent("project_duplicate")).toHaveLength(1))
    expect(sent("project_duplicate")[0]!.args.request).toEqual({ projectId: P, name: m.project_duplicate_name({ name: "Cygnus HOO" }), sessions: [S1], goals: true, notes: true, settings: true })
  })
})

describe("A locked Project's goals (PRJ-FR-25)", { timeout: TEST_MS }, () => {
  it.each(["closed", "archived"] as const)("lists the goals the library reports frozen at Close on a %s Project and offers no goal edit", async (lifecycle) => {
    const tally = { frames: 114, seconds: 34_200, unknownExposureFrames: 0, unknownImageTypeFrames: 0 }
    const frozen = { goal: { id: "g1", subjectId: "s1", kind: "integration", channel: "Ha", goalSeconds: 36_000 }, inProject: tally, captured: tally, met: false, qualityBars: [], unknownForBar: 0 }
    host({ project_list: () => [summary(lifecycle)], project_progress: () => ({ projectId: P, revision: 4, goals: [frozen], warnings: [] }) })
    renderAt(`/projects/${P}`)
    const table = await screen.findByRole("table", { name: m.project_goals_of({ name: "Cygnus HOO" }) })
    expect(await within(table).findByText(new RegExp(formatHours(36_000)))).toBeInTheDocument()
    expect(within(table).getAllByText(formatHours(34_200)).length).toBeGreaterThan(0)
    expect(within(table).queryByText(m.status_done())).toBeNull()
    expect(await screen.findByRole("button", { name: `${m.project_goals_edit()}…` })).toHaveAttribute("aria-disabled", "true")
  })
})

describe("A locked Project's Edit…", { timeout: TEST_MS }, () => {
  it("is disabled and says Project closed with the Duplicate pointer (PRJ-FR-25)", async () => {
    const user = userEvent.setup()
    host({ project_list: () => [summary("closed")] })
    renderAt(`/projects/${P}`)
    const trigger = await screen.findByRole("button", { name: m.project_noun() })
    act(() => trigger.focus())
    await user.keyboard("{Enter}")
    const edit = await screen.findByRole("menuitem", { name: new RegExp(m.project_edit()) })
    expect(edit).toHaveAttribute("aria-disabled", "true")
    expect(edit).toHaveAccessibleDescription(`${m.project_closed()} · ${m.project_duplicate()} ▸`)
  })
})

describe("Edit…", { timeout: TEST_MS }, () => {
  const record: Project = { id: P, name: "Cygnus HOO", notes: null, lifecycle: "open", closedAt: null, revision: 7, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z", subjects: [], rigIds: [], goals: [], goalTemplateId: null, balanceBandPercent: 10, planCriteria: EFFECTIVE }

  async function openEdit(user: ReturnType<typeof userEvent.setup>, sent: (command: string) => unknown[]) {
    const { client } = renderAt(`/projects/${P}`)
    await waitFor(() => expect(sent("project_get").length).toBeGreaterThan(0))
    // The Sessions tab's body replaces its loading page once its read lands; open the menu on the settled header.
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    const trigger = await screen.findByRole("button", { name: m.project_noun() })
    act(() => trigger.focus())
    await user.keyboard("{Enter}")
    const edit = await screen.findByRole("menuitem", { name: new RegExp(m.project_edit()) })
    await waitFor(() => expect(edit).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(edit)
    return { dialog: await screen.findByRole("dialog", { name: m.project_edit() }), client }
  }

  it("sends the revision of the record it opened on", async () => {
    const user = userEvent.setup()
    let revision = 7
    const { sent } = host({ project_get: () => ({ ...record, revision }), project_update: () => ({ ...record, name: "Cygnus HOO 2026", revision: 9 }) })
    const { dialog, client } = await openEdit(user, sent)
    // The record moves underneath the open dialog: the edit still names the revision it opened on.
    revision = 8
    await act(() => client.refetchQueries())
    await waitFor(() => expect(sent("project_get").length).toBeGreaterThan(1))
    const name = within(dialog).getByRole("textbox", { name: m.newproject_field_name() })
    await user.clear(name)
    await user.type(name, "Cygnus HOO 2026")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_update")).toHaveLength(1))
    expect(sent("project_update")[0]!.args).toEqual({ projectId: P, expectedRevision: 7, name: "Cygnus HOO 2026", notes: null })
  })

  it("closes on a conflict and never sends the stale edit again", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_get: () => record,
      project_update: () => {
        throw { code: "conflict", retry: "review", successors: [] }
      },
    })
    const { dialog } = await openEdit(user, sent)
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.project_edit() })).toBeNull())
    expect(sent("project_update")).toHaveLength(1)
  })
})

describe("Subjects and rigs…", { timeout: TEST_MS }, () => {
  const rig = (id: string, name: string) => ({ id, name, camera: null, telescope: null, focalLengthMm: null, pixelSizeUm: null, sensorWidthPx: null, sensorHeightPx: null, colorKind: null, decisionRevision: 1, state: "confirmed", provenance: { source: "user" } })
  const RIGS = [rig("rig-redcat", "RedCat"), rig("rig-esprit", "Esprit")]
  const subject = (id: string, targetId: string, designation: string) => ({ id, targetId, designation, name: null, deadline: null })
  const record: Project = {
    id: P,
    name: "Cygnus HOO",
    notes: null,
    lifecycle: "open",
    closedAt: null,
    revision: 4,
    createdAt: "2026-10-01T00:00:00Z",
    updatedAt: "2026-10-01T00:00:00Z",
    subjects: [subject("s1", "t-ngc7000", "NGC 7000"), subject("s2", "t-ic1396", "IC 1396")],
    rigIds: ["rig-redcat", "rig-esprit"],
    goalTemplateId: null, balanceBandPercent: 10,
    planCriteria: EFFECTIVE,
    goals: [],
  }
  const answers = (over: Record<string, Answer> = {}) => ({
    project_get: () => record,
    library_list_equipment: () => RIGS,
    project_set_subjects: () => ({ ...record, revision: 5, subjects: [record.subjects[0]!] }),
    project_set_rigs: () => ({ ...record, revision: 6, rigIds: ["rig-esprit"] }),
    ...over,
  })

  async function openSubjects(user: ReturnType<typeof userEvent.setup>) {
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    await screen.findByRole("heading", { name: m.project_subjects_rigs_title() })
    // The section's Edit… is the page's only Edit… button: the header's Edit… is in the Project ▾ menu.
    const edit = screen.getByRole("button", { name: `${m.project_edit()}…` })
    await waitFor(() => expect(edit).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(edit)
    return screen.findByRole("dialog", { name: m.project_subjects_rigs_title() })
  }

  it("replaces the subjects, then the rigs at the revision the first write returned", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers())
    const dialog = await openSubjects(user)
    const more = within(dialog).getByRole("button", { name: m.actions_for({ name: "IC 1396" }) })
    act(() => more.focus())
    await user.keyboard("{Enter}")
    await user.click(await screen.findByRole("menuitem", { name: m.project_remove_named({ name: "IC 1396" }) }))
    await waitFor(() => expect(within(dialog).queryByRole("rowheader", { name: "IC 1396" })).toBeNull())
    await user.click(within(dialog).getByRole("checkbox", { name: "RedCat" }))
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_set_rigs")).toHaveLength(1))
    expect(sent("project_set_subjects")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, subjects: [{ targetId: "t-ngc7000", name: null }] })
    expect(sent("project_set_rigs")[0]!.args).toEqual({ projectId: P, expectedRevision: 5, rigIds: ["rig-esprit"] })
    // Editing the criteria never adds or removes a session.
    expect(sent("project_add_sessions")).toEqual([])
    expect(sent("project_remove_sessions")).toEqual([])
  })

  it("sends only the list that changed", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers())
    const dialog = await openSubjects(user)
    await user.click(within(dialog).getByRole("checkbox", { name: "Esprit" }))
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(sent("project_set_rigs")).toHaveLength(1))
    expect(sent("project_set_rigs")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, rigIds: ["rig-redcat"] })
    expect(sent("project_set_subjects")).toEqual([])
  })

  it("saves with no rig", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers({ project_set_rigs: () => ({ ...record, revision: 5, rigIds: [] }) }))
    const dialog = await openSubjects(user)
    await user.click(within(dialog).getByRole("checkbox", { name: "RedCat" }))
    await user.click(within(dialog).getByRole("checkbox", { name: "Esprit" }))
    const save = within(dialog).getByRole("button", { name: m.settings_save() })
    expect(save).not.toHaveAttribute("aria-disabled", "true")
    await user.click(save)
    await waitFor(() => expect(sent("project_set_rigs")).toHaveLength(1))
    expect(sent("project_set_rigs")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, rigIds: [] })
  })
})

describe("Planner", { timeout: TEST_MS }, () => {
  it("opens the Planned view of Targets scoped to the Project and its rigs", async () => {
    const user = userEvent.setup()
    host()
    // The app's own routes, so the click lands on the real Targets page.
    const history = createMemoryHistory({ initialEntries: [`/projects/${P}`] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    await user.click(screen.getByRole("button", { name: "Planner" }))
    await waitFor(() => expect(history.location.pathname).toBe("/targets"))
    const search = new URLSearchParams(history.location.search)
    expect(search.get("project")).toBe(P)
    expect(search.get("rig")).toBe("project")
    expect(search.get("view")).toBe("planned")
    expect(await screen.findByRole("tab", { name: "Planned", selected: true })).toBeInTheDocument()
  })

  it("is not offered on a closed Project", async () => {
    host({ project_list: () => [summary("closed")], project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, lifecycle: "closed" } }) })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    expect(screen.queryByRole("button", { name: m.project_planner() })).toBeNull()
  })
})

describe("New Project… with a Target", { timeout: TEST_MS }, () => {
  it("opens with the Target page's Target as its subject and leaves the URL", async () => {
    host({ goal_template_list: () => [], library_list_equipment: () => [] })
    const { history } = renderAt("/projects?new=open&target=t-ngc7000&targetName=NGC%207000")
    const dialog = await screen.findByRole("dialog", { name: m.newproject_title() })
    expect(within(dialog).getByRole("rowheader", { name: "NGC 7000" })).toBeInTheDocument()
    await waitFor(() => expect(history.location.search).toBe(""))
  })
})

describe("Goals…", { timeout: TEST_MS }, () => {
  const record: Project = {
    id: P,
    name: "Cygnus HOO",
    notes: null,
    lifecycle: "open",
    closedAt: null,
    revision: 4,
    createdAt: "2026-10-01T00:00:00Z",
    updatedAt: "2026-10-01T00:00:00Z",
    subjects: [{ id: "s1", targetId: "t-ngc7000", designation: "NGC 7000", name: null, deadline: null }],
    rigIds: ["rig-redcat"],
    goalTemplateId: null, balanceBandPercent: 10,
    planCriteria: EFFECTIVE,
    goals: [{ id: "g1", subjectId: "s1", kind: "integration", channel: "Ha", goalSeconds: 36_000 }],
  }
  const HOO = { id: "hoo", name: "HOO", builtin: true, revision: 1, goals: [{ kind: "integration", channel: "Ha", goalSeconds: 36_000 }, { kind: "integration", channel: "OIII", goalSeconds: 36_000 }] }
  const answers = (over: Record<string, Answer> = {}) => ({
    project_get: () => record,
    goal_template_list: () => [HOO],
    project_set_goals: () => ({ ...record, revision: 5 }),
    project_apply_goal_template: () => ({ ...record, revision: 5, goals: HOO.goals.map((g, i) => ({ ...g, id: `h${i}`, subjectId: "s1" })) }),
    ...over,
  })

  async function openGoals(user: ReturnType<typeof userEvent.setup>) {
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    const edit = await screen.findByRole("button", { name: `${m.project_goals_edit()}…` })
    await waitFor(() => expect(edit).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(edit)
    const dialog = await screen.findByRole("dialog", { name: m.project_goals_edit() })
    return { dialog, subject: within(dialog).getByRole("region", { name: "NGC 7000" }) }
  }

  const save = (dialog: HTMLElement, user: ReturnType<typeof userEvent.setup>) => user.click(within(dialog).getByRole("button", { name: m.settings_save() }))

  it("adds a goal for the subject and replaces the list at the revision it read", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers())
    const { dialog, subject } = await openGoals(user)
    await user.click(within(subject).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: "OIII" }))
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_goals")).toHaveLength(1))
    expect(sent("project_set_goals")[0]!.args).toEqual({
      projectId: P,
      expectedRevision: 4,
      goals: [
        { targetId: "t-ngc7000", kind: "integration", channel: "Ha", goalSeconds: 36_000 },
        { targetId: "t-ngc7000", kind: "integration", channel: "OIII", goalSeconds: 36_000 },
      ],
    })
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.project_goals_edit() })).toBeNull())
  })

  it("edits the hours of a goal", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers())
    const { dialog, subject } = await openGoals(user)
    const hours = within(subject).getByRole("spinbutton", { name: m.goal_hours() })
    await user.clear(hours)
    await user.type(hours, "12")
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_goals")).toHaveLength(1))
    expect(sent("project_set_goals")[0]!.args).toMatchObject({ goals: [{ channel: "Ha", goalSeconds: 43_200 }] })
  })

  it("reads unmet, met, unmet as a goal goes 10 h, 9 h, 10 h, and the Project stays open (J22 S12)", async () => {
    const user = userEvent.setup()
    const IN_PROJECT_SECONDS = 34_200
    let goalSeconds = 36_000
    const tally = { frames: 114, seconds: IN_PROJECT_SECONDS, unknownExposureFrames: 0, unknownImageTypeFrames: 0 }
    const { sent } = host(
      answers({
        project_get: () => ({ ...record, goals: [{ ...record.goals[0]!, goalSeconds }] }),
        project_set_goals: (fields) => {
          goalSeconds = (fields.goals as { goalSeconds: number }[])[0]!.goalSeconds
          return { ...record, revision: 5 }
        },
        project_progress: () => ({
          projectId: P,
          revision: 4,
          warnings: [],
          goals: [{ goal: { ...record.goals[0]!, goalSeconds }, inProject: tally, captured: tally, met: IN_PROJECT_SECONDS >= goalSeconds, qualityBars: [], unknownForBar: 0 }],
        }),
      }),
    )
    const status = () => within(screen.getByRole("table", { name: m.project_goals_of({ name: "Cygnus HOO" }) })).queryByText(m.status_done())
    const setHours = async (hours: string) => {
      const edit = await screen.findByRole("button", { name: `${m.project_goals_edit()}…` })
      await waitFor(() => expect(edit).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(edit)
      const dialog = await screen.findByRole("dialog", { name: m.project_goals_edit() })
      const field = within(within(dialog).getByRole("region", { name: "NGC 7000" })).getByRole("spinbutton", { name: m.goal_hours() })
      await user.clear(field)
      await user.type(field, hours)
      await save(dialog, user)
      await waitFor(() => expect(screen.queryByRole("dialog", { name: m.project_goals_edit() })).toBeNull())
    }
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    await waitFor(() => expect(sent("project_progress").length).toBeGreaterThan(0))
    expect(status()).toBeNull()
    await setHours("9")
    await waitFor(() => expect(status()).not.toBeNull())
    await setHours("10")
    await waitFor(() => expect(status()).toBeNull())
    expect(sent("project_set_goals").map((c) => (c.args.goals as { goalSeconds: number }[])[0]!.goalSeconds)).toEqual([32_400, 36_000])
    expect(sent("project_close")).toEqual([])
  })

  it("asks before a template replaces the goals, then shows what the library kept", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers())
    const { subject } = await openGoals(user)
    await user.click(within(subject).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: m.goal_from_template() }))
    fireEvent.click(await screen.findByRole("menuitem", { name: "HOO" }))
    const ask = await screen.findByRole("alertdialog", { name: m.project_goals_replace_title({ scope: "NGC 7000", template: "HOO" }) })
    expect(sent("project_apply_goal_template")).toEqual([])
    await user.click(within(ask).getByRole("button", { name: m.goal_apply_template() }))
    await waitFor(() => expect(sent("project_apply_goal_template")).toHaveLength(1))
    expect(sent("project_apply_goal_template")[0]!.args).toEqual({ projectId: P, expectedRevision: 4, templateId: "hoo", targetId: "t-ngc7000", groupId: null })
    await waitFor(() => expect(within(subject).getAllByRole("spinbutton", { name: m.goal_hours() })).toHaveLength(2))
  })

  it("applies a template to a subject without goals at once", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers({ project_get: () => ({ ...record, goals: [] }) }))
    const { subject } = await openGoals(user)
    await user.click(within(subject).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: m.goal_from_template() }))
    fireEvent.click(await screen.findByRole("menuitem", { name: "HOO" }))
    await waitFor(() => expect(sent("project_apply_goal_template")).toHaveLength(1))
    expect(screen.queryByRole("alertdialog")).toBeNull()
  })

  it("keeps the draft when Save fails", async () => {
    const user = userEvent.setup()
    const { sent } = host(
      answers({
        project_set_goals: () => {
          throw { code: "persistence_failure", retry: "retry", successors: [] }
        },
      }),
    )
    const { dialog, subject } = await openGoals(user)
    const hours = within(subject).getByRole("spinbutton", { name: m.goal_hours() })
    await user.clear(hours)
    await user.type(hours, "12")
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_goals")).toHaveLength(1))
    expect(screen.getByRole("dialog", { name: m.project_goals_edit() })).toBeInTheDocument()
    expect(within(subject).getByRole("spinbutton", { name: m.goal_hours() })).toHaveValue(12)
  })

  it("closes on a stale revision and never sends it again", async () => {
    const user = userEvent.setup()
    const { sent } = host(
      answers({
        project_set_goals: () => {
          throw { code: "conflict", retry: "review", successors: [] }
        },
      }),
    )
    const { dialog } = await openGoals(user)
    await save(dialog, user)
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.project_goals_edit() })).toBeNull())
    expect(sent("project_set_goals")).toHaveLength(1)
  })

  const pickHoo = async (subject: HTMLElement, user: ReturnType<typeof userEvent.setup>) => {
    await user.click(within(subject).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: m.goal_from_template() }))
    fireEvent.click(await screen.findByRole("menuitem", { name: "HOO" }))
  }

  it("says unsaved edits are lost only when the list has unsaved edits", async () => {
    const user = userEvent.setup()
    host(answers())
    const { subject } = await openGoals(user)
    await pickHoo(subject, user)
    const clean = await screen.findByRole("alertdialog", { name: m.project_goals_replace_title({ scope: "NGC 7000", template: "HOO" }) })
    expect(within(clean).queryByText(m.project_goals_unsaved_lost())).toBeNull()
    await user.click(within(clean).getByRole("button", { name: m.verb_cancel() }))
    await user.click(within(subject).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: "OIII" }))
    await pickHoo(subject, user)
    const dirty = await screen.findByRole("alertdialog", { name: m.project_goals_replace_title({ scope: "NGC 7000", template: "HOO" }) })
    expect(within(dirty).getByText(m.project_goals_unsaved_lost())).toBeInTheDocument()
  })

  it("keeps a panel's saved goals and their quality bar when the panel list is older than the goals", async () => {
    const user = userEvent.setup()
    const panelGoals: Project["goals"] = [
      { id: "g1", subjectId: "s1", kind: "integration", channel: "Ha", goalSeconds: 36_000 },
      { id: "g2", subjectId: "s1", groupId: "panel-2", kind: "frame_count", channel: "OIII", goalFrames: 50, qualityBars: [{ criterion: "max_fwhm_median", maxArcsec: 2.5 }] },
    ]
    // project_inputs still answers revision 4 with no panel; the record is already at 5 with a panel's goals.
    const { sent } = host(answers({ project_get: () => ({ ...record, revision: 5, goals: panelGoals }) }))
    const { dialog } = await openGoals(user)
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_goals")).toHaveLength(1))
    expect(sent("project_set_goals")[0]!.args.goals).toEqual(
      expect.arrayContaining([
        { targetId: "t-ngc7000", groupId: "panel-2", kind: "frame_count", channel: "OIII", goalFrames: 50, qualityBars: [{ criterion: "max_fwhm_median", maxArcsec: 2.5 }] },
      ]),
    )
  })

  it("asks before a template changes a saved goal the draft removed", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers())
    const { subject } = await openGoals(user)
    await user.click(within(subject).getByRole("button", { name: m.goal_remove_goal({ channel: "Ha" }) }))
    await pickHoo(subject, user)
    await screen.findByRole("alertdialog", { name: m.project_goals_replace_title({ scope: "NGC 7000", template: "HOO" }) })
    expect(sent("project_apply_goal_template")).toEqual([])
  })

  it("asks before a template changes a saved goal with its own quality bar", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers({ project_get: () => ({ ...record, goals: [{ id: "g9", subjectId: "s1", kind: "frame_count", channel: "SII", goalFrames: 40, qualityBars: [{ criterion: "usable_only" }] }] }) }))
    const { subject } = await openGoals(user)
    await pickHoo(subject, user)
    await screen.findByRole("alertdialog", { name: m.project_goals_replace_title({ scope: "NGC 7000", template: "HOO" }) })
    expect(sent("project_apply_goal_template")).toEqual([])
  })

  it("shows a failed template write and retries it", async () => {
    const user = userEvent.setup()
    const { sent } = host(
      answers({
        project_get: () => ({ ...record, goals: [] }),
        project_apply_goal_template: () => {
          throw { code: "persistence_failure", retry: "retry", successors: [] }
        },
      }),
    )
    const { dialog, subject } = await openGoals(user)
    await pickHoo(subject, user)
    await waitFor(() => expect(sent("project_apply_goal_template")).toHaveLength(1))
    const error = await within(dialog).findByText((text) => text.startsWith(m.project_goals_template_failed({ reason: "" }).trim()))
    expect(error).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(sent("project_apply_goal_template")).toHaveLength(2))
  })

  it("asks before a retry discards a row added after the template failed", async () => {
    const user = userEvent.setup()
    const { sent } = host(
      answers({
        project_get: () => ({ ...record, goals: [] }),
        project_apply_goal_template: () => {
          throw { code: "persistence_failure", retry: "retry", successors: [] }
        },
      }),
    )
    const { dialog, subject } = await openGoals(user)
    await pickHoo(subject, user)
    await within(dialog).findByText((text) => text.startsWith(m.project_goals_template_failed({ reason: "" }).trim()))
    await user.click(within(subject).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: "SII" }))
    await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
    await screen.findByRole("alertdialog", { name: m.project_goals_replace_title({ scope: "NGC 7000", template: "HOO" }) })
    expect(sent("project_apply_goal_template")).toHaveLength(1)
  })

  it("edits one of two goals on the same channel and keeps the other", async () => {
    const user = userEvent.setup()
    const { sent } = host(answers({ project_get: () => ({ ...record, goals: [...record.goals, { id: "g2", subjectId: "s1", kind: "frame_count", channel: "Ha", goalFrames: 100 }] }) }))
    const { dialog, subject } = await openGoals(user)
    const frames = within(subject).getByRole("spinbutton", { name: m.goal_frames() })
    // Select and overtype: a cleared amount reads as no frames goal, which shows the hours field.
    await user.tripleClick(frames)
    await user.keyboard("120")
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_goals")).toHaveLength(1))
    expect(sent("project_set_goals")[0]!.args.goals).toEqual([
      { targetId: "t-ngc7000", kind: "integration", channel: "Ha", goalSeconds: 36_000 },
      { targetId: "t-ngc7000", kind: "frame_count", channel: "Ha", goalFrames: 120 },
    ])
  })
})

describe("Sessions box count", { timeout: TEST_MS }, () => {
  it("shows the count once, with no rows line", async () => {
    host({})
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    expect(screen.queryByText(m.table_row_count({ count: 1, n: "1" }))).toBeNull()
    expect(screen.queryByText(/^\d+ rows?$/)).toBeNull()
  })
})

describe("Sessions step frame counts", { timeout: TEST_MS }, () => {
  type Inclusion = ProjectInputs_Serialize["desired"]["captures"][number]["inclusion"]
  const capture = (n: number, inclusion: Inclusion) => ({ captureKey: `c${n}`, sessionId: S1, copies: [], inclusion, qualityWhenAdded: "usable" as const })
  const included: Inclusion = { state: "included", basis: "usable" }
  const unusable: Inclusion = { state: "excluded", basis: "unusable" }
  const user: Inclusion = { state: "excluded", basis: "user" }
  const run = async (captures: ReturnType<typeof capture>[]) => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures } }) })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
  }
  const many = (n: number, inclusion: Inclusion, from: number) => Array.from({ length: n }, (_, i) => capture(from + i, inclusion))

  it("shows the Unusable-excluded lights as their own count", async () => {
    await run([...many(3, included, 0), ...many(2, unusable, 10)])
    expect(await screen.findByText("3 / 5")).toBeInTheDocument()
    expect(screen.getByText(m.project_unusable_excluded({ count: "2" }))).toBeInTheDocument()
  })

  it("shows no Unusable count when none are Unusable", async () => {
    await run(many(3, included, 0))
    expect(await screen.findByText("3 / 3")).toBeInTheDocument()
    expect(screen.queryByText(/Unusable excluded/)).toBeNull()
  })

  it("does not count the user's own exclusions as Unusable", async () => {
    await run([...many(3, included, 0), ...many(2, user, 10)])
    expect(await screen.findByText("3 / 5")).toBeInTheDocument()
    expect(screen.queryByText(/Unusable excluded/)).toBeNull()
  })

  type Quality = "usable" | "unusable" | { verification_pending: { previous: "unusable" } }
  const KEY = "capture-v1|type=light|night=2026-09-12@x|filter=Ha|exposure_s=300"
  /** The Library's read of one session: each asset live, with its logical quality. */
  const detail = (id: string, qualities: Record<string, Quality>) => ({ detail: { summary: { session: { id, key: KEY } }, assets: Object.keys(qualities).map((a) => ({ id: a, quality: "usable", availability: "available" })), members: Object.entries(qualities).map(([a, q]) => ({ copies: [a], contentSha256: null, applicableQuality: q, duplicateCandidate: false })) } })
  const held = (inclusions: Inclusion[]) => inclusions.map((inc, i) => ({ ...capture(i, inc), copies: [{ assetId: `a${i}` }] })) as ReturnType<typeof capture>[]
  const cell = (fraction: string) => screen.getByText(fraction).closest("td, [role=cell], [role=gridcell]")!.textContent
  const label = (n: number) => m.project_unusable_excluded({ count: String(n) })

  it("moves an applied light out and back when the Library rejects and restores it", async () => {
    let qualities: Record<string, Quality> = { a0: "usable", a1: "usable" }
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([included, included]) } }), library_session: () => detail(S1, qualities) })
    const { client } = renderAt(`/projects/${P}`)
    await screen.findByText("2 / 2")
    expect(cell("2 / 2")).toBe("2 / 2")
    qualities = { a0: "usable", a1: "unusable" }
    await act(() => client.refetchQueries())
    await screen.findByText("1 / 2")
    expect(cell("1 / 2")).toBe(`1 / 2${label(1)}`)
    qualities = { a0: "usable", a1: "usable" }
    await act(() => client.refetchQueries())
    await screen.findByText("2 / 2")
    expect(cell("2 / 2")).toBe("2 / 2")
  })

  it("offers Use Unusable frames for a light the Library rejected after Apply", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([included, included]) } }), library_session: () => detail(S1, { a0: "usable", a1: "unusable" }) })
    renderAt(`/projects/${P}`)
    await screen.findByText("1 / 2")
    fireEvent.contextMenu(screen.getByText("1 / 2"))
    expect(await screen.findByRole("menuitem", { name: `${m.project_use_unusable()}…` })).toBeInTheDocument()
  })

  it("does not count a pending recheck of an Unusable mark as Unusable", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([included, included]) } }), library_session: () => detail(S1, { a0: "usable", a1: { verification_pending: { previous: "unusable" } } }) })
    renderAt(`/projects/${P}`)
    await screen.findByText("1 / 2")
    expect(cell("1 / 2")).toBe("1 / 2")
  })

  it("tells the user how many frames await verification after a cancelled scan", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([included, included]) } }), library_session: () => detail(S1, { a0: { verification_pending: { previous: "unusable" } }, a1: { verification_pending: { previous: "unusable" } } }) })
    renderAt(`/projects/${P}`)
    const title = await screen.findByText(m.project_frames_await_verification({ count: "2" }))
    expect(title.closest('[role="status"]')).not.toBeNull()
  })

  it("shows no verification notice when nothing is pending", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([included]) } }), library_session: () => detail(S1, { a0: "usable" }) })
    renderAt(`/projects/${P}`)
    await screen.findByText("1 / 1")
    expect(screen.queryByText(/await verification|awaits verification/)).toBeNull()
  })

  it("keeps an explicitly included light out of the Unusable count", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([{ state: "included", basis: "explicit" }]) } }), library_session: () => detail(S1, { a0: "unusable" }) })
    renderAt(`/projects/${P}`)
    await screen.findByText("1 / 1")
    expect(cell("1 / 1")).toBe("1 / 1")
  })

  it("includes a light Unusable when added once the Library restores it", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: held([unusable]) } }), library_session: () => detail(S1, { a0: "usable" }) })
    renderAt(`/projects/${P}`)
    await screen.findByText("1 / 1")
    expect(cell("1 / 1")).toBe("1 / 1")
  })

  it("keeps an unread session's stored count when another session loads", async () => {
    const S2 = "55555555-5555-5555-5555-555555555555"
    const captures = [{ ...capture(0, included), copies: [{ assetId: "a0" }] }, { ...capture(1, unusable), sessionId: S2, copies: [{ assetId: "b0" }] }] as ReturnType<typeof capture>[]
    const sessions = [...INPUTS.desired.sessions, { ...INPUTS.desired.sessions[0]!, sessionId: S2 }]
    host({
      project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, sessions, captures } }),
      library_session: (args) => ((args as { sessionId?: string }).sessionId === S2 ? new Promise(() => {}) : detail(S1, { a0: "usable" })),
    })
    renderAt(`/projects/${P}`)
    await screen.findByText("1 / 1")
    expect(cell("0 / 1")).toBe(`0 / 1${label(1)}`)
  })

  it("says one Unusable light in the singular in every locale", () => {
    expect(m.project_unusable_excluded({ count: "1" }, { locale: "pt-BR" })).toBe("1 Inutilizável excluído")
    expect(m.project_unusable_excluded({ count: "2" }, { locale: "pt-BR" })).toBe("2 Inutilizáveis excluídos")
    expect(m.project_unusable_excluded({ count: "1" }, { locale: "en-GB" })).toBe("1 Unusable excluded")
  })

  it("counts only the Unusable lights when both kinds are excluded", async () => {
    await run([...many(3, included, 0), ...many(2, unusable, 10), ...many(4, user, 20)])
    expect(await screen.findByText("3 / 9")).toBeInTheDocument()
    expect(screen.getByText(m.project_unusable_excluded({ count: "2" }))).toBeInTheDocument()
  })
})

describe("Held frames of a frozen Project (LIB-FR-18)", { timeout: TEST_MS }, () => {
  const copy = (assetId: string) => ({ captureKey: `k-${assetId}`, sessionId: S1, copies: [{ assetId }], inclusion: { state: "included" as const, basis: "usable" as const }, qualityWhenAdded: "usable" as const })
  it.each(["closed", "archived"] as const)("marks the trashed copy of a %s Project Trashed and leaves its live sibling plain", async (lifecycle) => {
    const inputs = { ...INPUTS, desired: { ...INPUTS.desired, lifecycle, captures: [copy("live-a"), copy("gone-a")] }, heldFrames: [{ captureKey: "k-live-a", assetId: "live-a", state: "resolved" as const }, { captureKey: "k-gone-a", assetId: "gone-a", state: "trashed" as const }] }
    host({ project_list: () => [summary(lifecycle)], project_inputs: () => inputs })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    const marks = await screen.findAllByText(m.status_trashed())
    expect(marks).toHaveLength(1)
    expect(marks[0]).toHaveAttribute("data-asset-id", "gone-a")
    expect(document.querySelector("[data-asset-id='live-a']")).toBeNull()
  })
})

describe("Apply and suggestions need a subject and a rig (J20 S9)", { timeout: TEST_MS }, () => {
  const suggestion = { sessionId: S1, subjectId: "s1", targetId: "t-ngc7000", rigId: "rig-redcat", basis: { groupingRevision: 3, calibrationGeneration: 2 }, blockers: [] }
  const withInputs = () => ({ project_inputs: () => ({ ...INPUTS, suggestions: [suggestion] }) })
  const cases: [string, ProjectSummary, string][] = [
    ["no subject", { ...summary(), subjects: [] }, m.project_subject_required()],
    ["no rig", { ...summary(), rigCount: 0 }, m.project_rig_required()],
  ]

  it.each(cases)("disables Apply and both suggestion buttons with %s, and the hover names it", async (_name, header, reason) => {
    host({ ...withInputs(), project_list: () => [header] })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    const apply = await screen.findByRole("button", { name: `${m.project_apply()}…` })
    expect(apply).toHaveAttribute("aria-disabled", "true")
    expect(apply).toHaveAccessibleDescription(expect.stringContaining(reason))
    const addAll = await screen.findByRole("button", { name: m.project_add_suggested({ count: 1 }) })
    expect(addAll).toHaveAttribute("aria-disabled", "true")
    expect(addAll).toHaveAccessibleDescription(expect.stringContaining(reason))
  })

  it("disables Apply with no sessions and names why", async () => {
    host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, sessions: [], captures: [] } }) })
    renderAt(`/projects/${P}`)
    const apply = await screen.findByRole("button", { name: `${m.project_apply()}…` })
    await waitFor(() => expect(apply).toHaveAttribute("aria-disabled", "true"))
    expect(apply).toHaveAccessibleDescription(expect.stringContaining(m.project_apply_needs_sessions()))
  })

  it("refuses Apply in the sheet opened from the URL when the Project has no sessions", async () => {
    const { sent } = host({ project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, sessions: [], captures: [] } }) })
    renderAt(`/projects/${P}?stage=view&apply=open`)
    const dialog = await screen.findByRole("dialog")
    const reason = m.project_apply_needs_sessions()
    await waitFor(() => expect(within(dialog).getByRole("button", { name: m.project_apply() })).toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).getByRole("button", { name: m.project_apply() })).toHaveAccessibleDescription(expect.stringContaining(reason))
    expect(sent("project_apply")).toHaveLength(0)
  })

  it("sends one add call for a double click and disables Add while it is pending", async () => {
    const { sent } = host({ ...withInputs(), project_add_sessions: () => new Promise(() => {}) })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    const add = await screen.findByRole("button", { name: "Add 1 session" })
    fireEvent.click(add)
    await waitFor(() => expect(add).toHaveAttribute("aria-disabled", "true"))
    fireEvent.click(add)
    expect(sent("project_add_sessions")).toHaveLength(1)
    expect(add).toHaveAccessibleDescription(expect.stringContaining("Adding sessions"))
  })

  it("shows the row Add reason only on hover or focus, not before", async () => {
    host({ ...withInputs(), project_list: () => [{ ...summary(), subjects: [] }] })
    renderAt(`/projects/${P}`)
    const user = userEvent.setup()
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    // The suggestion table is the second with row menus; its row menu is the last one.
    await user.click((await screen.findAllByRole("button", { name: m.actions_for({ name: "–" }) })).at(-1)!)
    const add = await screen.findByRole("menuitem", { name: m.verb_add() })
    expect(add).toHaveAccessibleDescription(m.project_subject_required())
    expect(screen.queryByText(m.project_subject_required(), { selector: ":not(.sr-only)" })).toBeNull()
    await user.hover(add)
    expect((await screen.findAllByText(m.project_subject_required())).some((e) => !e.classList.contains("sr-only"))).toBe(true)
  })

  it("enables Apply and Add suggested with one subject and one rig", async () => {
    host(withInputs())
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    await waitFor(() => expect(screen.getByRole("button", { name: `${m.project_apply()}…` })).not.toHaveAttribute("aria-disabled", "true"))
    expect(await screen.findByRole("button", { name: m.project_add_suggested({ count: 1 }) })).not.toHaveAttribute("aria-disabled", "true")
  })

  it("PRJ-AC-39: a suggestion with unsettled flats reads Choose its flats first and its Add is disabled, then enabled once flats are pinned", async () => {
    const user = userEvent.setup()
    const unsettled = { ...suggestion, blockers: [{ blocker: "calibration_unsettled" as const, kinds: ["flat" as const, "dark" as const] }] }
    let current = unsettled
    host({ project_inputs: () => ({ ...INPUTS, suggestions: [current] }) })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    // Two kinds are unsettled; the row names both at once (F-40).
    const both = m.domain_join_choose_kinds({ kinds: "flats and darks" })
    expect(await screen.findByText(both)).toBeInTheDocument()
    await user.click((await screen.findAllByRole("button", { name: m.actions_for({ name: "–" }) })).at(-1)!)
    const add = await screen.findByRole("menuitem", { name: m.verb_add() })
    expect(add).toHaveAttribute("aria-disabled", "true")
    expect(add).toHaveAccessibleDescription(expect.stringContaining(both))
    cleanup()
    current = { ...suggestion }
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    await user.click((await screen.findAllByRole("button", { name: m.actions_for({ name: "–" }) })).at(-1)!)
    expect(await screen.findByRole("menuitem", { name: m.verb_add() })).not.toHaveAttribute("aria-disabled", "true")
  })

  it("review-7 probe 1: Add suggested names each suggestion's Target and basis, so the library refuses one that moved", async () => {
    const user = userEvent.setup()
    const { sent } = host({ ...withInputs(), project_add_sessions: () => ({ ...INPUTS.desired }) })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    const addAll = await screen.findByRole("button", { name: m.project_add_suggested({ count: 1 }) })
    await waitFor(() => expect(addAll).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(addAll)
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
    expect(sent("project_add_sessions")[0]!.args.sessions).toEqual([{ sessionId: S1, expected: suggestion.basis, targetId: "t-ngc7000" }])
  })
})

describe("Progress warnings and group names (PRJ-FR-11, PRJ-FR-27)", { timeout: TEST_MS }, () => {
  const rig = { project_inputs: () => INPUTS, rig_filters_get: () => ({ equipment: { name: "RedCat" }, filters: [] }) }

  it("shows an exposure mismatch as a warning on the Project", async () => {
    host({
      ...rig,
      project_progress: () => ({ projectId: P, revision: 4, goals: [], warnings: [{ kind: "exposure_mismatch", targetId: "tg", subjectId: "t", rigId: "rig", channel: "Ha", lightExposures: ["300"], darkExposures: ["180", "600"] }] }),
    })
    renderAt(`/projects/${P}`)
    expect(await screen.findByText("Exposure mismatch for NGC 7000 on RedCat, channel Ha: lights 300, darks 180, 600")).toBeInTheDocument()
  })

  it("says the progress could not be read, and retries", async () => {
    let fail = true
    const { sent } = host({
      project_progress: () => {
        if (fail) throw { kind: "unreachable" }
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      },
    })
    renderAt(`/projects/${P}`)
    expect(await screen.findByText("The goal progress couldn't be read")).toBeInTheDocument()
    expect(screen.queryByText(m.projects_no_goals())).toBeNull()
    expect(screen.queryByRole("table", { name: /goals/i })).toBeNull()
    fail = false
    const before = sent("project_progress").length
    fireEvent.click(screen.getAllByRole("button", { name: /retry/i })[0]!)
    await waitFor(() => expect(sent("project_progress").length).toBeGreaterThan(before))
    await waitFor(() => expect(screen.queryByText("The goal progress couldn't be read")).toBeNull())
    expect((await screen.findAllByText(m.projects_no_goals())).length).toBeGreaterThan(0)
  })

  it("prefills a split with the rig's name and the next number", async () => {
    host({ ...rig, project_inputs: () => ({ ...INPUTS, desired: { ...INPUTS.desired, captures: [{ captureKey: "c0", sessionId: S1, copies: [], inclusion: { state: "included", basis: "usable" }, qualityWhenAdded: "usable" }] } }), project_progress: () => ({ projectId: P, revision: 4, goals: [], warnings: [] }) })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    fireEvent.click(await screen.findByRole("checkbox", { name: "Select all 1 shown" }))
    fireEvent.click(await screen.findByRole("button", { name: /^Split group/ }))
    const name = await screen.findByRole("textbox", { name: "Name" })
    await waitFor(() => expect(name).toHaveValue("RedCat · 2"))
  })

  const G2 = "55555555-5555-5555-5555-555555555555"
  const G3 = "66666666-6666-6666-6666-666666666666"
  const group = (id: string, name: string) => ({ ...INPUTS.desired.groups[0]!, id, name, position: 1 })
  const withGroups = (...names: string[]) => () => ({
    ...INPUTS,
    desired: { ...INPUTS.desired, groups: [INPUTS.desired.groups[0]!, ...names.map((name, i) => group([G2, G3][i]!, name))], captures: [] },
  })
  const openSplit = async () => {
    fireEvent.click(await screen.findByRole("checkbox", { name: "Select all 1 shown" }))
    fireEvent.click(await screen.findByRole("button", { name: /^Split group/ }))
    return screen.findByRole("textbox", { name: "Name" })
  }

  it("offers no name while the rig's name is unread, and saves the split unnamed", async () => {
    const { sent } = host({ ...rig, rig_filters_get: () => new Promise(() => {}), project_split_group: () => INPUTS.desired })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Rig · Framing 1" })
    expect(await openSplit()).toHaveValue("")
    fireEvent.click(await screen.findByRole("button", { name: "Split" }))
    await waitFor(() => expect(sent("project_split_group")).toHaveLength(1))
    expect(sent("project_split_group")[0]!.args.name).toBeNull()
  })

  it("offers the first split name no group uses, not the count plus one", async () => {
    host({ ...rig, project_inputs: withGroups("RedCat", "RedCat · 3") })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "RedCat · 3" })
    const name = await openSplit()
    await waitFor(() => expect(name).toHaveValue("RedCat · 2"))
  })

  it("never offers a split name whose folder another group already has", async () => {
    host({ ...rig, project_inputs: withGroups("redcat-2", "Other") })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "redcat-2" })
    const name = await openSplit()
    await waitFor(() => expect(name).toHaveValue("RedCat · 3"))
  })

  it("offers the split name the Library's folder rule leaves free: Red+Cat-2 takes the RedCat-2 folder", async () => {
    host({ ...rig, project_inputs: withGroups("Red+Cat-2") })
    renderAt(`/projects/${P}`)
    await screen.findByRole("rowheader", { name: "Red+Cat-2" })
    const name = await openSplit()
    await waitFor(() => expect(name).toHaveValue("RedCat · 3"))
  })
})

describe("Project sessions and suggestions carry the duplicates badge (LIB-FR-22, LIB-AC-24)", { timeout: TEST_MS }, () => {
  const S2 = "55555555-5555-5555-5555-555555555555"
  const KEY = "capture-v1|type=light|night=2026-09-12@x|filter=Ha|exposure_s=300"
  const suggestion = { sessionId: S2, subjectId: "s1", targetId: "t-ngc7000", rigId: "rig-redcat", basis: { groupingRevision: 3, calibrationGeneration: 2 }, blockers: [] }
  const read = (args: Record<string, unknown>) => {
    const id = String(args.sessionId ?? args.id)
    return { detail: { summary: { session: { id, key: KEY }, duplicates: id === S1 ? { copies: 2, bytes: 104_000_000 } : null }, assets: [], members: [], associations: [] } }
  }

  it("shows the badge on a held session's row and none on a session without duplicates", async () => {
    host({ library_session: read, project_inputs: () => ({ ...INPUTS, suggestions: [suggestion] }) })
    renderAt(`/projects/${P}`)
    const held = await screen.findByRole("button", { name: "2 copies · 104 MB" })
    expect(held.closest("table")).not.toBeNull()
    const suggestions = await screen.findByRole("table", { name: m.project_suggestions_of({ name: "Cygnus HOO" }) })
    await waitFor(() => expect(within(suggestions).getAllByRole("cell").some((c) => c.textContent === "–")).toBe(true))
    expect(within(suggestions).queryByRole("button", { name: /copies/ })).toBeNull()
  })

  it("shows the badge on a suggestion row that has duplicates", async () => {
    const withCopies = (args: Record<string, unknown>) => {
      const out = read(args)
      if (String(args.sessionId ?? args.id) === S2) out.detail.summary.duplicates = { copies: 1, bytes: 52_000_000 }
      return out
    }
    host({ library_session: withCopies, project_inputs: () => ({ ...INPUTS, suggestions: [suggestion] }) })
    renderAt(`/projects/${P}`)
    const suggestions = await screen.findByRole("table", { name: m.project_suggestions_of({ name: "Cygnus HOO" }) })
    expect(await within(suggestions).findByRole("button", { name: "1 copy · 52.0 MB" })).toBeInTheDocument()
  })

  it("puts no badge on the Project's own row in the Projects list", async () => {
    host({ library_session: read, project_rows: () => [{ ...summary(), work: null }] })
    renderAt("/projects")
    expect(await screen.findByText("Cygnus HOO")).toBeInTheDocument()
    expect(screen.queryByRole("columnheader", { name: m.sessions_column_duplicates() })).toBeNull()
    expect(screen.queryByRole("button", { name: /cop(y|ies)/ })).toBeNull()
    expect(screen.queryByText(/cop(y|ies) ·/)).toBeNull()
  })
})
