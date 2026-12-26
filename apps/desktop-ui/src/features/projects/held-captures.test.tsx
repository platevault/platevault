/**
 * Held sessions on the Sessions step (066 VSEL-FR-10/15, J25 S2/S2a/S7c/S7d,
 * J22 S15a): the row shows availability, readiness and last-observed counts,
 * and Frames… lists the logical frames so single ones can be left out and
 * restored, each write naming only the ticked capture keys.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { NativePathWire, ProjectInputs_Serialize, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { formatDateTime } from "@/lib/format"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { resetApplyRuns } from "./apply-run"
import { ProjectPage } from "./project-page"

const P = "11111111-1111-1111-1111-111111111111"
const G1 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000
const summary: ProjectSummary = { id: P, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

const copy = (id: string) => ({ assetId: id, decisionRevision: 1, fingerprint: {} })
const capture = (i: number, inclusion: object) => ({ captureKey: `a${i}`, sessionId: "s1", copies: [copy(`a${i}`)], inclusion, qualityWhenAdded: "usable" })
/** a0 included, a1 left out by the user, a2 included with no live copy, a3 Unusable used by the user. */
const captures = [{ ...capture(0, { state: "included", basis: "usable" }), copies: [copy("a0"), copy("a4")] }, capture(1, { state: "excluded", basis: "user" }), capture(2, { state: "included", basis: "usable" }), capture(3, { state: "included", basis: "explicit" })]

function inputs(over: { lifecycle?: "open" | "closed" | "archived"; heldFrames?: unknown[] } = {}): ProjectInputs_Serialize {
  return {
    desired: {
      projectId: P,
      revision: 4,
      lifecycle: over.lifecycle ?? "open",
      settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") },
      groups: [{ id: G1, rigId: "rig-redcat", name: "RedCat · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: ["t-old"] }],
      sessions: [{ sessionId: "s1", groupId: G1, placement: "framing", targetId: "t-old", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-09-20T00:00:00Z", site: { state: "unknown" as const } }],
      captures,
    },
    keywords: { group: "GROUP", panel: "PANEL" },
    folders: [],
    pending: [],
    suggestions: [],
    panels: [],
    panelOffers: [],
    heldFrames: over.heldFrames ?? [],
  } as unknown as ProjectInputs_Serialize
}

const capturedAt = (i: number) => `2026-09-18T2${i}:00:00Z`
const asset = (i: number, availability: string) => ({ id: `a${i}`, availability, relativePath: path(`light_${i}.fits`), lastObservedAt: "2026-10-01T00:00:00Z", effective: { dateObs: capturedAt(i) } })
/** `unusable` lists the lights the Library calls Unusable. */
const detail = (unusable: readonly number[] = [3]) => ({
  detail: {
    summary: { session: { id: "s1", key: "capture-v1|type=light|night=2026-09-18|filter=Ha|exposure_s=300", framing: null, dateBasis: null }, locationIds: ["loc-1"], availability: "offline", lastObservedAt: "2026-10-01T00:00:00Z", assetCount: 3, captureCount: 3, provisional: false, successors: [] },
    assets: [asset(0, "available"), asset(1, "available"), asset(2, "offline"), asset(3, "available"), asset(4, "available")],
    members: [0, 1, 2, 3].map((i) => ({ copies: [`a${i}`], contentSha256: null, applicableQuality: unusable.includes(i) ? "unusable" : "usable", duplicateCandidate: false })),
    associations: [{ sessionId: "s1", kind: "target", subjectId: "t-new", state: "confirmed", evidence: [{ kind: "footprint", overlap: 0.9, qualified: true }], provenance: "user", observationBasis: {}, decisionRevision: 1 }],
    lineage: [],
  },
  targetAssessments: [],
})
const admission = { intake: { sessionId: "s1", groupingRevision: 1, decisionRevision: 1, superseded: false, targetConfirmed: true, rigId: "rig", reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 }, blockers: [] }
const record = { id: P, name: "NGC 7000 HOO", notes: null, lifecycle: "open", closedAt: null, revision: 4, createdAt: "2026-09-01T00:00:00Z", updatedAt: "2026-09-01T00:00:00Z", subjects: [{ id: "sub", targetId: "t-ngc7000", designation: "NGC 7000", name: null }], rigIds: ["rig-redcat"], goals: [] }

const ioFailure = { code: "persistence_failure", retry: "retry", identity: null, scope: null, currentRevision: null, successors: [], window: null, correction: null, field: null }

/** `failTargets` fails each Target read while set; `failSetFrames(n)` fails the n-th frames write (from 1); `unusable` as in `detail`. */
function host(opts: { failTargets?: boolean; failSetFrames?: (n: number) => boolean; unusable?: readonly number[]; lifecycle?: "open" | "closed" | "archived"; heldFrames?: unknown[] } = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  const state = { failTargets: opts.failTargets ?? false }
  let frameWrites = 0
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "library_list_locations":
      case "library_list_operations":
      case "project_previous_items":
      case "prepare_profiles":
        return []
      case "project_list":
        return [{ ...summary, lifecycle: opts.lifecycle ?? "open" }]
      case "project_get":
        return { ...record, lifecycle: opts.lifecycle ?? "open" }
      case "project_inputs":
        return inputs(opts)
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "library_session":
        return detail(opts.unusable)
      case "pix_session_intake":
        return admission
      case "targets_get":
        if (state.failTargets) throw ioFailure
        return { row: { target: { id: "t-new", designation: "IC 5070", aliases: [], commonName: "Pelican Nebula", objectType: "nebula", coordinates: null, provenance: "catalogue", providerId: null } } }
      case "project_set_frames":
        frameWrites += 1
        if (opts.failSetFrames?.(frameWrites)) throw ioFailure
        return { ...inputs().desired, revision: (fields.expectedRevision as number) + 1 }
      default:
        return null
    }
  })
  return { state, sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderSessions() {
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}`] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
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

async function openFrames() {
  const user = userEvent.setup()
  const row = (await screen.findByRole("rowheader", { name: /18 Sep/ })).closest("tr")!
  await user.click(within(row).getByRole("button", { name: /actions/i }))
  await user.click(await screen.findByRole("menuitem", { name: `${m.project_frames_open()}…` }))
  const dialog = await screen.findByRole("dialog")
  await within(dialog).findByText("light_0.fits")
  return { user, dialog }
}

async function sessionMenu(name: string) {
  const user = userEvent.setup()
  const row = (await screen.findByRole("rowheader", { name: /18 Sep/ })).closest("tr")!
  await user.click(within(row).getByRole("button", { name: /actions/i }))
  await user.click(await screen.findByRole("menuitem", { name: `${name}…` }))
  return user
}

const rowOf = (dialog: HTMLElement, name: string) => within(dialog).getByRole("rowheader", { name }).closest("tr")!

describe("held sessions (J25 S2/S2a, J22 S15a)", { timeout: TEST_MS }, () => {
  it("shows availability, last-observed frames, the new Target and its evidence on the held row", async () => {
    host()
    renderSessions()
    expect(await screen.findByText(`${m.project_held_last_observed({ count: "1" })} · ${formatDateTime("2026-10-01T00:00:00Z")}`)).toBeInTheDocument()
    expect(await screen.findByText(m.project_held_target_changed({ target: "IC 5070" }))).toBeInTheDocument()
    expect(screen.getByText(m.session_evidence_pointing())).toBeInTheDocument()
    expect(screen.getByText(m.status_offline())).toBeInTheDocument()
  })

  it("names the other physical copy of a frame, and none for a single copy (VSEL-AC-15)", async () => {
    host()
    renderSessions()
    const { dialog } = await openFrames()
    expect(within(rowOf(dialog, "light_0.fits")).getByText("light_4.fits")).toBeInTheDocument()
    expect(within(rowOf(dialog, "light_1.fits")).queryByText("light_4.fits")).toBeNull()
  })

  it("shows each frame's capture time, not its last observation, under Captured", async () => {
    host()
    renderSessions()
    const { dialog } = await openFrames()
    expect(within(rowOf(dialog, "light_0.fits")).getByText(formatDateTime(capturedAt(0)))).toBeInTheDocument()
    expect(within(dialog).queryByText(formatDateTime("2026-10-01T00:00:00Z"))).not.toBeInTheDocument()
  })

  it("stages frame choices: Cancel sends no write", async () => {
    const h = host()
    renderSessions()
    const { user, dialog } = await openFrames()
    await user.click(within(dialog).getByRole("checkbox", { name: /light_0\.fits/ }))
    await user.click(within(dialog).getByRole("checkbox", { name: /light_2\.fits/ }))
    await user.click(await within(dialog).findByRole("button", { name: m.project_leave_out_frames() }))
    expect(within(rowOf(dialog, "light_0.fits")).getByText(m.import_phase_excluded())).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    expect(h.sent("project_set_frames")).toHaveLength(0)
  })

  it("Confirm sends exactly the staged keys once per choice", async () => {
    const h = host()
    renderSessions()
    const { user, dialog } = await openFrames()
    await user.click(within(dialog).getByRole("checkbox", { name: /light_0\.fits/ }))
    await user.click(within(dialog).getByRole("checkbox", { name: /light_2\.fits/ }))
    await user.click(await within(dialog).findByRole("button", { name: m.project_leave_out_frames() }))
    await waitFor(() => expect(within(dialog).queryByText(m.project_frames_selected({ count: 2 }))).not.toBeInTheDocument())
    await user.click(within(dialog).getByRole("checkbox", { name: /light_1\.fits/ }))
    await user.click(await within(dialog).findByRole("button", { name: m.project_follow_library() }))
    expect(h.sent("project_set_frames")).toHaveLength(0)
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(h.sent("project_set_frames")).toHaveLength(2))
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    const [first, second] = h.sent("project_set_frames").map((c) => c.args)
    expect(first).toMatchObject({ expectedRevision: 4, captureKeys: ["a0", "a2"], choice: "exclude" })
    expect(second).toMatchObject({ expectedRevision: 5, captureKeys: ["a1"], choice: "follow_library" })
    expect(h.sent("project_set_frames")).toHaveLength(2)
  })

  it("Follow the Library undoes Use Unusable on the same frame", async () => {
    const h = host()
    renderSessions()
    const { user, dialog } = await openFrames()
    await user.click(within(rowOf(dialog, "light_3.fits")).getByRole("button", { name: /actions/i }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_follow_library() }))
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(h.sent("project_set_frames")).toHaveLength(1))
    expect(h.sent("project_set_frames")[0]!.args).toMatchObject({ captureKeys: ["a3"], choice: "follow_library" })
  })

  it("shows an error with Retry when the new Target cannot be read, then the Target after Retry", async () => {
    const h = host({ failTargets: true })
    renderSessions()
    expect(await screen.findByText(m.project_held_status_unavailable())).toBeInTheDocument()
    expect(screen.queryByText(m.project_held_target_changed({ target: "…" }))).not.toBeInTheDocument()
    h.state.failTargets = false
    await userEvent.setup().click(screen.getByRole("button", { name: m.verb_retry() }))
    expect(await screen.findByText(m.project_held_target_changed({ target: "IC 5070" }))).toBeInTheDocument()
    expect(screen.getByText(m.session_evidence_pointing())).toBeInTheDocument()
  })

  it("a failed second write keeps the first one saved and Retry sends only the unsaved choice", async () => {
    const h = host({ failSetFrames: (n) => n === 2 })
    renderSessions()
    const { user, dialog } = await openFrames()
    await user.click(within(rowOf(dialog, "light_0.fits")).getByRole("button", { name: /actions/i }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_leave_out_frames() }))
    await user.click(within(rowOf(dialog, "light_1.fits")).getByRole("button", { name: /actions/i }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_follow_library() }))
    const reads = h.sent("project_inputs").length
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(h.sent("project_set_frames")).toHaveLength(2))
    const one = m.project_frames_count({ count: 1, n: "1" })
    expect(await within(dialog).findByText(m.project_frames_partial({ saved: one, remaining: one }))).toBeInTheDocument()
    await waitFor(() => expect(h.sent("project_inputs").length).toBeGreaterThan(reads))
    await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(h.sent("project_set_frames")).toHaveLength(3))
    expect(h.sent("project_set_frames")[2]!.args).toMatchObject({ expectedRevision: 5, captureKeys: ["a1"], choice: "follow_library" })
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
  })
})

describe("the held session's menu stages frame choices (VSEL-FR-10/12/15, J25 S7c/S7d)", { timeout: TEST_MS }, () => {
  it("Leave out frames opens the staged choice; Cancel sends no write", async () => {
    const h = host()
    renderSessions()
    const user = await sessionMenu(m.project_leave_out_frames())
    const dialog = await screen.findByRole("dialog")
    await within(dialog).findByText("light_0.fits")
    expect(within(rowOf(dialog, "light_0.fits")).getByText(m.import_phase_excluded())).toBeInTheDocument()
    expect(h.sent("project_set_frames")).toHaveLength(0)
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    expect(h.sent("project_set_frames")).toHaveLength(0)
  })

  it("Follow the Library undoes Use Unusable too, saved only on Confirm", async () => {
    const h = host()
    renderSessions()
    const user = await sessionMenu(m.project_follow_library())
    const dialog = await screen.findByRole("dialog")
    await within(dialog).findByText("light_0.fits")
    expect(h.sent("project_set_frames")).toHaveLength(0)
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(h.sent("project_set_frames")).toHaveLength(1))
    expect(h.sent("project_set_frames")[0]!.args).toMatchObject({ expectedRevision: 4, captureKeys: ["a1", "a3"], choice: "follow_library" })
  })

  it("Use Unusable frames opens the staged choice and writes nothing before Confirm", async () => {
    const h = host({ unusable: [0, 3] })
    renderSessions()
    const user = await sessionMenu(m.project_use_unusable())
    const dialog = await screen.findByRole("dialog")
    await within(dialog).findByText("light_0.fits")
    expect(within(rowOf(dialog, "light_0.fits")).getByText(m.project_frame_state_included())).toBeInTheDocument()
    expect(h.sent("project_set_frames")).toHaveLength(0)
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(h.sent("project_set_frames")).toHaveLength(1))
    expect(h.sent("project_set_frames")[0]!.args).toMatchObject({ expectedRevision: 4, captureKeys: ["a0"], choice: "include" })
  })
})

describe("a frame of a Closed or Archived Project that went to the Trash (VSEL-AC-25)", { timeout: TEST_MS }, () => {
  const heldFrames = [
    { captureKey: "a0", assetId: "a0", state: "resolved" },
    { captureKey: "a3", assetId: "a3", state: "trashed" },
  ]
  const fraction = (included: number, total: number) => `${included} / ${total}`
  it.each(["closed", "archived"] as const)("lists it marked Trashed and leaves it out of the %s Project's totals", async (lifecycle) => {
    host({ lifecycle, heldFrames })
    renderSessions()
    const { dialog } = await openFrames()
    expect(within(rowOf(dialog, "light_3.fits")).getByText(m.status_trashed())).toBeInTheDocument()
    expect(within(rowOf(dialog, "light_0.fits")).queryByText(m.status_trashed())).toBeNull()
    await userEvent.setup().click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    const row = (await screen.findByRole("rowheader", { name: /18 Sep/ })).closest("tr")!
    expect(within(row).getByText(fraction(2, 3))).toBeInTheDocument()
  })

  it("counts the same light in the totals while its copy is not Trashed", async () => {
    host({ lifecycle: "closed", heldFrames: [{ captureKey: "a3", assetId: "a3", state: "resolved" }] })
    renderSessions()
    const row = (await screen.findByRole("rowheader", { name: /18 Sep/ })).closest("tr")!
    expect(within(row).getByText(fraction(3, 4))).toBeInTheDocument()
  })

  it("offers no choice for a Trashed light of an open Project", async () => {
    host({ heldFrames })
    renderSessions()
    const { dialog } = await openFrames()
    await userEvent.setup().click(within(dialog).getByRole("checkbox", { name: /light_3\.fits/ }))
    expect(await within(dialog).findByRole("button", { name: m.project_leave_out_frames() })).toHaveAttribute("aria-disabled", "true")
  })
})
