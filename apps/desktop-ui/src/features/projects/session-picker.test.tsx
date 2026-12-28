/**
 * Add sessions… on the Sessions step over a mocked library host (066
 * VSEL-FR-03 to 09, J21 S3-S8): the picker lists the Project's suggestions
 * with their reason and geometry, filters never drop the selection, the sky
 * view and the table highlight each other, the summary leaves the offline
 * session's last-observed frames out of the verified total, and adding sends
 * the explicit add with each row's basis.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Availability, NativePathWire, ProjectInputs_Serialize, ProjectSuggestion, ProjectSummary } from "@/api/ipc"
import { createQueryClient, libraryKey } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { formatCount, formatDegrees, formatDuration, numberText } from "@/lib/format"
import { createShellRouter } from "@/routes"
import { resetApplyRuns } from "./apply-run"
import { ProjectPage } from "./project-page"
import { type PickerAdd, SessionPicker } from "./session-picker"

const P = "11111111-1111-1111-1111-111111111111"
const G1 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000

const summary: ProjectSummary = { id: P, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

interface Fixture {
  id: string
  night: string
  filter: string
  availability?: Availability
  frames: number
  framing: { raDeg: number | null; decDeg: number | null; skyAngleDeg?: number | null } | null
  blockers?: ProjectSuggestion["blockers"]
  /** What the Library's picker read says of the row. */
  fov?: "equipment" | "header"
  separationDeg?: number
  overlapPercent?: number
  /** A session of another rig: not a suggestion, and its add brings the rig. */
  other?: boolean
  /** A session of another Target: its add brings the Target. */
  target?: { id: string; designation: string }
}

const SESSIONS: Fixture[] = [
  { id: "s-18-ha", night: "2026-09-18", filter: "Ha", frames: 2, framing: { raDeg: 314.8, decDeg: 44.6, skyAngleDeg: 10 }, fov: "equipment", separationDeg: 0.11, overlapPercent: 82.4 },
  { id: "s-19-oiii", night: "2026-09-19", filter: "OIII", frames: 3, framing: { raDeg: 315.4, decDeg: 44.9 }, fov: "equipment", separationDeg: 0.7 },
  { id: "s-12-off", night: "2026-09-12", filter: "Ha", availability: "offline", frames: 4, framing: { raDeg: 314.78, decDeg: 44.52, skyAngleDeg: 10 }, fov: "equipment", separationDeg: 0.03, overlapPercent: 95 },
  { id: "s-20-none", night: "2026-09-20", filter: "OIII", frames: 1, framing: null, blockers: [{ blocker: "calibration_unsettled", kinds: ["flat"] }] },
  { id: "s-21-esprit", night: "2026-09-21", filter: "Ha", frames: 1, framing: { raDeg: 316, decDeg: 45, skyAngleDeg: 20 }, fov: "header", separationDeg: 1.3, other: true },
]

/** A settled session with no pointing, of a Target the Project does not have yet. */
const NEW_TARGET: Fixture = { id: "s-22-m31", night: "2026-09-22", filter: "Ha", frames: 1, framing: null, target: { id: "t-m31", designation: "M 31" }, other: true }
let withNewTarget = false
let pickerFails = false
/** The session admission read answers (only the calibration overlay reads it). */
let withAdmission = false
let detailFails: string | null = null
/** The next `project_add_sessions` is refused as a conflict: a decision moved since the read. */
let refuseAdd = false
/** The decision revision the picker's rows carry; a refused add moves it on, as a decision made since the read. */
let rowRevision = 3
const library = () => (withNewTarget ? [...SESSIONS, NEW_TARGET] : SESSIONS)

/** Reads held open until released, by read: "picker" or a session id. */
const holds = new Map<string, { promise: Promise<void>; release: () => void }>()
/** Reads that fail, by the same key. */
const failing = new Set<string>()
/** Sessions the next session reads call retired. */
const retired = new Set<string>()
/** The basis revision the next picker read carries. */
let listRevision = 1
/** Per read: how many are in flight, and how the last one ended. */
const inflight = new Map<string, number>()
const last = new Map<string, "ok" | "error">()
/** What the last picker read that succeeded listed, at which basis revision. */
let lastList: { revision: number; ids: string[] } = { revision: 0, ids: [] }
/** The test a read belongs to. */
let generation = 0

function hold(key: string) {
  let release!: () => void
  const promise = new Promise<void>((resolve) => (release = resolve))
  holds.set(key, { promise, release })
}

function release(key: string) {
  holds.get(key)?.release()
  holds.delete(key)
}

/** One read through the host: held while its key is held, failed while it fails, and tracked either way. A read
 *  a finished test left behind no longer counts. */
async function serve<T>(key: string, produce: () => T): Promise<T> {
  const mine = generation
  const count = (by: number) => mine === generation && inflight.set(key, Math.max(0, (inflight.get(key) ?? 0) + by))
  count(1)
  try {
    await holds.get(key)?.promise
    if (failing.has(key)) throw new Error(`${key} read failed`)
    const out = produce()
    if (mine === generation) last.set(key, "ok")
    return out
  } catch (e) {
    if (mine === generation) last.set(key, "error")
    throw e
  } finally {
    count(-1)
  }
}

const settledRead = (key: string) => (inflight.get(key) ?? 0) === 0 && last.get(key) === "ok"

/** Why a sent row was not settled and visible when it was sent: an empty list means it was. */
function unsettled(rows: readonly { sessionId: string; basis: { groupingRevision: number } }[]): string[] {
  return rows.flatMap((r) => [
    ...(settledRead("picker") ? [] : [`${r.sessionId}: picker read not settled`]),
    ...(lastList.ids.includes(r.sessionId) ? [] : [`${r.sessionId}: not in the last picker read`]),
    ...(r.basis.groupingRevision === lastList.revision ? [] : [`${r.sessionId}: basis of an older picker read`]),
    ...(settledRead(r.sessionId) ? [] : [`${r.sessionId}: session read not settled`]),
    ...(retired.has(r.sessionId) ? [`${r.sessionId}: retired`] : []),
  ])
}

const suggestion = (f: Fixture): ProjectSuggestion => ({ sessionId: f.id, subjectId: "sub", targetId: "t-ngc7000", rigId: "rig-redcat", basis: { groupingRevision: 1, calibrationGeneration: 2 }, decisionRevision: 3, blockers: f.blockers ?? [] })

/** The Library's picker row: the Project's suggestions first, then other rigs, each in geometry order. */
const readRow = (f: Fixture) => ({
  sessionId: f.id,
  targetId: f.target?.id ?? "t-ngc7000",
  targetDesignation: f.target?.designation ?? "NGC 7000",
  rigId: f.other ? "rig-esprit" : "rig-redcat",
  rigName: f.other ? "Esprit" : "RedCat",
  suggested: !f.other,
  addsTarget: f.target !== undefined,
  addsRig: f.other === true,
  basis: { groupingRevision: listRevision, calibrationGeneration: 2 },
  decisionRevision: rowRevision,
  blockers: f.blockers ?? [],
  fov: f.fov ? { field: { widthDeg: 5.38, heightDeg: 3.6 }, provenance: f.fov } : null,
  separationDeg: f.separationDeg ?? null,
  overlapPercent: f.overlapPercent ?? null,
  joins: f.other ? { groupId: null, name: "Esprit · Framing 1", framingUnknown: f.framing === null } : { groupId: G1, name: "RedCat · Framing 1", framingUnknown: f.framing === null },
})

/** The read's order: suggestions, then the rest; footprint, then pointing only, then Position unknown. */
function pickerRead() {
  const tier = (f: Fixture) => (f.other ? 10 : 0) + (f.overlapPercent !== undefined ? 0 : f.separationDeg !== undefined ? 1 : 2)
  const live = library().filter((f) => !withdrawn.includes(f.id))
  const rows = [...live].sort((a, b) => tier(a) - tier(b) || (b.overlapPercent ?? 0) - (a.overlapPercent ?? 0) || (a.separationDeg ?? 0) - (b.separationDeg ?? 0)).map(readRow)
  lastList = { revision: listRevision, ids: rows.map((r) => r.sessionId) }
  return { projectId: P, rows }
}

/** Sessions the next `project_inputs` and picker reads leave out. */
let withdrawn: string[] = []
/** Sessions the Project already holds, as the Sessions step lists them. */
let held: string[] = []
let client: ReturnType<typeof createQueryClient> | null = null

function inputs(): ProjectInputs_Serialize {
  return {
    desired: {
      projectId: P,
      revision: 4,
      lifecycle: "open",
      settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") },
      groups: [{ id: G1, rigId: "rig-redcat", name: "RedCat · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: [] }],
      sessions: held.map((sessionId) => ({ sessionId, groupId: G1, placement: "framing" as const, targetId: "t-ngc7000", groupingRevision: 1, calibrationGeneration: 2, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } })),
      captures: [],
    },
    keywords: { group: "GROUP", panel: "PANEL" },
    folders: [],
    pending: [],
    suggestions: SESSIONS.filter((f) => !f.other && !withdrawn.includes(f.id)).map(suggestion),
    panels: [],
    panelOffers: [],
    heldFrames: [],
  }
}

const key = (f: Fixture) => `capture-v1|type=light|night=${f.night}|filter=${f.filter}|exposure_s=300`

function session(id: string) {
  const f = [...SESSIONS, NEW_TARGET].find((s) => s.id === id)!
  const availability = retired.has(id) ? "retired" : (f.availability ?? "available")
  const assets = Array.from({ length: f.frames }, (_, i) => ({ id: `${id}-a${i}`, availability, effective: { object: "NGC 7000", width: 6248, height: 4176, binningX: 1, gain: 100, offset: 50, setTemperatureC: -10, dateObs: `${f.night}T21:00:00Z` } }))
  return {
    detail: {
      summary: { session: { id, key: key(f), framing: f.framing, dateBasis: null }, locationIds: ["loc-1"], availability, lastObservedAt: "2026-10-01T00:00:00Z", assetCount: f.frames, captureCount: f.frames, provisional: false, successors: [] },
      assets,
      members: assets.map((a) => ({ copies: [a.id], contentSha256: null, applicableQuality: "usable", duplicateCandidate: false })),
    },
    targetAssessments: [],
  }
}

const record = { id: P, name: "NGC 7000 HOO", notes: null, lifecycle: "open", closedAt: null, revision: 4, createdAt: "2026-09-01T00:00:00Z", updatedAt: "2026-09-01T00:00:00Z", subjects: [{ id: "sub", targetId: "t-ngc7000", designation: "NGC 7000", name: null }], rigIds: ["rig-redcat"], goals: [] }
const rig = { equipment: { id: "rig-redcat", name: "RedCat", camera: "ASI2600MM", telescope: "RedCat 51", focalLengthMm: 250, pixelSizeUm: 3.76, sensorWidthPx: 6248, sensorHeightPx: 4176, colorKind: "mono", decisionRevision: 1, state: "confirmed", provenance: "user" }, filters: { equipmentId: "rig-redcat", revision: 1, filters: [] }, bands: [] }
const target = { row: { target: { id: "t-ngc7000", designation: "NGC 7000", aliases: [], commonName: null, objectType: "neb", coordinates: { raDeg: 314.75, decDeg: 44.5, frame: "icrs" }, provenance: "seed", providerId: null } } }

function host() {
  const calls: { command: string; args: Record<string, unknown> }[] = []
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
        return [summary]
      case "project_get":
        return record
      case "project_inputs":
        return inputs()
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_session_picker":
        return serve("picker", () => {
          if (pickerFails) throw new Error("picker read failed")
          return pickerRead()
        })
      case "library_session":
        return serve(String(fields.sessionId), () => {
          if (fields.sessionId === detailFails) throw new Error("detail read failed")
          return session(String(fields.sessionId))
        })
      case "pix_session_intake":
        if (!withAdmission) return null
        return {
          intake: { sessionId: fields.sessionId, groupingRevision: 1, decisionRevision: 1, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 },
          calibration: { sessionId: fields.sessionId, generation: 5, matchingPending: false, dark: { state: "unresolved" }, flat: { state: "unresolved" }, bias: { state: "unresolved" } },
          health: { dark: "intact", flat: "intact", bias: "intact" },
          blockers: [],
        }
      case "calibration_candidates":
      case "calibration_better_matches":
        return []
      case "rig_filters_get":
        return rig
      case "targets_get":
        return target
      case "project_add_sessions":
        if (refuseAdd) {
          refuseAdd = false
          rowRevision = 4
          throw { code: "conflict", identity: "s-18-ha", scope: null, retry: "review", currentRevision: 4, successors: [], window: null, correction: null }
        }
        return { ...inputs().desired, revision: 5 }
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderSessions() {
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}`] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  client = createQueryClient()
  render(<AppRoot router={createShellRouter(history, pages)} client={client} />)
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
  withdrawn = []
  held = []
  withNewTarget = false
  pickerFails = false
  withAdmission = false
  refuseAdd = false
  rowRevision = 3
  detailFails = null
  for (const key of [...holds.keys()]) release(key)
  generation += 1
  failing.clear()
  retired.clear()
  inflight.clear()
  last.clear()
  listRevision = 1
  lastList = { revision: 0, ids: [] }
  resetApplyRuns()
  act(() => setLocale("en-GB"))
})

async function openPicker() {
  const user = userEvent.setup()
  await user.click(await screen.findByRole("button", { name: `${m.project_add_sessions()}…` }))
  const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
  await within(dialog).findByRole("rowheader", { name: /18 Sep/ })
  return { user, dialog }
}

const rowNames = (dialog: HTMLElement) => within(dialog).getAllByRole("rowheader").map((r) => r.textContent ?? "")

/** The picker on its own, with the rows each Add sends and why any of them was not settled and visible. */
function renderPicker() {
  const sends: string[][] = []
  const violations: string[] = []
  const add = (rows: PickerAdd[]) => {
    violations.push(...unsettled(rows))
    sends.push(rows.map((r) => r.sessionId))
    return Promise.resolve({ ok: true as const, data: null })
  }
  const history = createMemoryHistory({ initialEntries: ["/picker"] })
  const Page = () => {
    const [sky, onSky] = useState(false)
    return <SessionPicker projectId={P} projectName="NGC 7000 HOO" unavailable={null} add={add} confirmAndAdd={() => Promise.reject(new Error("not used"))} sky={sky} onSky={onSky} onClose={() => {}} />
  }
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/picker", component: Page })]
  client = createQueryClient()
  render(<AppRoot router={createShellRouter(history, pages)} client={client} />)
  return { sends, violations }
}

const ADD_NAMES = new Set<string>(Array.from({ length: 10 }, (_, k) => m.project_add_confirm({ count: k, n: formatCount(k) })))
const addButton = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: (name) => ADD_NAMES.has(name) })
const selectMatchingButton = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: m.project_add_select_matching() })

/** Refetch a read now, without waiting for it: a held read would never let the wait end. */
function refetch(key: string) {
  act(() => void client!.invalidateQueries({ queryKey: key === "picker" ? libraryKey("projectSessionPicker") : libraryKey("librarySession", key) }))
}

/** Let a render that follows a read land. */
const flush = () => act(() => new Promise((resolve) => setTimeout(resolve, 0)))

describe("Add sessions… (J21 S3-S8)", { timeout: TEST_MS }, () => {
  it("lists each suggestion with its reason in the read's order, Position unknown last and another rig after them", async () => {
    host()
    renderSessions()
    const { dialog } = await openPicker()
    await waitFor(() => expect(rowNames(dialog)).toHaveLength(5))
    const names = rowNames(dialog)
    expect(names[0]).toMatch(/12 Sep/)
    expect(names[1]).toMatch(/18 Sep/)
    expect(names[2]).toMatch(/19 Sep/)
    expect(names[3]).toMatch(/20 Sep/)
    expect(names[4]).toMatch(/21 Sep/)
    expect(within(dialog).getAllByText(m.domain_candidate_reason({ target: "NGC 7000", rig: "RedCat" })).length).toBe(3)
    expect(within(dialog).getByText(m.domain_join_choose_flats())).toBeInTheDocument()
    expect(within(dialog).getAllByText(m.project_add_fov_equipment()).length).toBeGreaterThan(0)
    // 19 Sep has a pointing and a confirmed-equipment field but no sky angle: the field still names its provenance.
    const pointed = within(dialog).getByRole("rowheader", { name: /19 Sep/ }).closest("tr")!
    expect(within(pointed).getByText(m.project_add_fov_equipment())).toBeInTheDocument()
    expect(within(dialog).queryByText(m.project_add_pointing_only())).toBeNull()
  })

  it("reads a session without pointing as Position unknown with no distance, sorted last of the suggestions", async () => {
    host()
    renderSessions()
    const { dialog } = await openPicker()
    const none = within(dialog).getByRole("rowheader", { name: /20 Sep/ }).closest("tr")!
    expect(within(none).getByText(m.project_search_position_unknown())).toBeInTheDocument()
    expect(within(none).queryByText(/0\.00/)).toBeNull()
    expect(within(none).getAllByText("–").length).toBeGreaterThanOrEqual(2)
    expect(within(none).getByText(new RegExp(m.project_framing_unknown()))).toBeInTheDocument()
    const named = within(dialog).getByRole("rowheader", { name: /18 Sep/ }).closest("tr")!
    expect(within(named).getByText(`${numberText(82)} %`)).toBeInTheDocument()
    expect(within(named).getByText(formatDegrees(0.11, 2))).toBeInTheDocument()
  })

  it("names the rig an add brings and the new group it joins", async () => {
    host()
    renderSessions()
    const { dialog } = await openPicker()
    const esprit = within(dialog).getByRole("rowheader", { name: /21 Sep/ }).closest("tr")!
    expect(within(esprit).getByText(m.project_add_adds_rig({ rig: "Esprit" }))).toBeInTheDocument()
    expect(within(esprit).getByText(m.project_add_joins_new({ name: "Esprit · Framing 1" }))).toBeInTheDocument()
    expect(within(esprit).getByText(m.project_add_fov_header())).toBeInTheDocument()
    const redcat = within(dialog).getByRole("rowheader", { name: /18 Sep/ }).closest("tr")!
    expect(within(redcat).queryByText(new RegExp(m.project_add_adds_rig({ rig: "" })))).toBeNull()
  })

  it("keeps the selection when a filter hides it and Select matching adds the rows shown", async () => {
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    await user.click(within(within(dialog).getAllByRole("group", { name: m.filter_bar_label() })[0]!).getByRole("button", { name: new RegExp(`^${m.run_col_channel()}`) }))
    await user.click(await screen.findByRole("menuitemcheckbox", { name: /OIII/ }))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(rowNames(dialog).every((n) => /19 Sep|20 Sep/.test(n))).toBe(true))
    expect(within(dialog).getByText(m.project_add_selected_outside({ n: "1" }))).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.project_add_select_matching() }))
    // The blocked 20 Sep session stays out.
    expect(within(dialog).getByText(m.project_sessions_selected({ count: 2 }))).toBeInTheDocument()
    // Add sends what the count names: the session the filter hides and the one it shows.
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 2, n: "2" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
    expect((sent("project_add_sessions")[0]!.args as { sessions: { sessionId: string }[] }).sessions.map((r) => r.sessionId)).toEqual(["s-18-ha", "s-19-oiii"])
  })

  it("links a footprint click to its table row", async () => {
    host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("switch", { name: m.project_add_sky() }))
    const footprint = within(dialog).getByRole("button", { name: /18 Sep/, pressed: false })
    await user.click(footprint)
    expect(within(dialog).getByRole("button", { name: /18 Sep/, pressed: true })).toBeInTheDocument()
    const row = within(dialog).getByRole("rowheader", { name: /18 Sep/ }).closest("tr")!
    expect(row).toHaveAttribute("aria-current")
  })

  it("shares Sky coverage between the Sessions step and the picker (VSEL-FR-07)", async () => {
    host()
    renderSessions()
    const user = userEvent.setup()
    const onStep = await screen.findByRole("switch", { name: m.project_add_sky() })
    expect(onStep).not.toBeChecked()
    await user.click(onStep)
    await user.click(await screen.findByRole("button", { name: `${m.project_add_sessions()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
    const inPicker = within(dialog).getByRole("switch", { name: m.project_add_sky() })
    expect(inPicker).toBeChecked()
    await user.click(inPicker)
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(screen.getByRole("switch", { name: m.project_add_sky() })).not.toBeChecked()
  })

  it("links a footprint click on the Sessions step to its held row (VSEL-FR-07)", async () => {
    held = ["s-18-ha", "s-19-oiii"]
    host()
    renderSessions()
    const user = userEvent.setup()
    await user.click(await screen.findByRole("switch", { name: m.project_add_sky() }))
    // The suggestions list names the same sessions, so scope to the held table.
    const table = await screen.findByRole("table", { name: m.common_sessions_of({ name: "NGC 7000 HOO" }) })
    const row = (await within(table).findByRole("rowheader", { name: /18 Sep/ })).closest("tr")!
    expect(row).not.toHaveAttribute("aria-current")
    await user.click(await screen.findByRole("button", { name: /18 Sep/, pressed: false }))
    expect(row).toHaveAttribute("aria-current")
    expect(within(table).getByRole("rowheader", { name: /19 Sep/ }).closest("tr")).not.toHaveAttribute("aria-current")
  })

  it("links a held row's hover and focus to its footprint on the Sessions step (VSEL-FR-07)", async () => {
    held = ["s-18-ha", "s-19-oiii"]
    host()
    renderSessions()
    const user = userEvent.setup()
    await user.click(await screen.findByRole("switch", { name: m.project_add_sky() }))
    const table = await screen.findByRole("table", { name: m.common_sessions_of({ name: "NGC 7000 HOO" }) })
    const row = (name: RegExp) => within(table).getByRole("rowheader", { name }).closest("tr")!
    expect(await screen.findByRole("button", { name: /18 Sep/, pressed: false })).toBeInTheDocument()
    await user.hover(row(/18 Sep/))
    expect(screen.getByRole("button", { name: /18 Sep/, pressed: true })).toBeInTheDocument()
    expect(screen.getByRole("button", { name: /19 Sep/, pressed: false })).toBeInTheDocument()
    act(() => row(/19 Sep/).focus())
    expect(screen.getByRole("button", { name: /19 Sep/, pressed: true })).toBeInTheDocument()
    expect(screen.getByRole("button", { name: /18 Sep/, pressed: false })).toBeInTheDocument()
  })

  it("leaves offline last-observed frames out of the total and names them", async () => {
    host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    await user.click(within(dialog).getByRole("checkbox", { name: /12 Sep/ }))
    const total = within(dialog).getByText(m.project_add_total()).closest("div")!
    expect(within(total).getByText(`${formatCount(2)} · ${formatDuration(600)}`)).toBeInTheDocument()
    const unresolved = within(dialog).getByText(m.project_add_unresolved()).closest("div")!
    expect(within(unresolved).getByText(new RegExp(m.project_add_last_observed({ count: 4, n: "4" })))).toBeInTheDocument()
    const offline = within(dialog).getByRole("rowheader", { name: /12 Sep/ }).closest("tr")!
    expect(within(offline).getByText(m.project_add_last_observed({ count: 4, n: "4" }))).toBeInTheDocument()
  })

  it("offers Reconnect and Locate a copy on the offline row only", async () => {
    host()
    renderSessions()
    const { user, dialog } = await openPicker()
    // The offline row and the calibration-blocked row carry a menu; the available rows carry none.
    const menus = within(dialog).getAllByRole("button", { name: new RegExp(`^${m.actions_for({ name: "" })}`) })
    expect(menus).toHaveLength(2)
    await user.click(within(within(dialog).getByRole("rowheader", { name: /12 Sep/ }).closest("tr")!).getByRole("button", { name: new RegExp(`^${m.actions_for({ name: "" })}`) }))
    expect(await screen.findByRole("menuitem", { name: m.project_add_reconnect() })).toBeInTheDocument()
    expect(screen.getByRole("menuitem", { name: m.project_add_locate() })).toBeInTheDocument()
  })

  it("answers a blocked session's calibration in an overlay, without leaving the picker (F-40)", async () => {
    withAdmission = true
    host()
    renderSessions()
    const { user, dialog } = await openPicker()
    const row = within(dialog).getByRole("rowheader", { name: /20 Sep/ }).closest("tr")!
    await user.click(within(row).getByRole("button", { name: new RegExp(`^${m.actions_for({ name: "" })}`) }))
    await user.click(await screen.findByRole("menuitem", { name: m.project_add_calibration_answer_ellipsis() }))
    const overlay = await screen.findByRole("dialog", { name: /^Calibration of / })
    // Every kind the session owes is on offer at once.
    for (const kind of ["bias", "dark", "flat"]) expect((await within(overlay).findAllByText(new RegExp(kind, "i"))).length).toBeGreaterThan(0)
    expect(within(overlay).getAllByRole("row").length).toBeGreaterThanOrEqual(4)
    await user.click(within(overlay).getByRole("button", { name: m.status_done() }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: /Calibration of/ })).toBeNull())
    expect(screen.getByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })).toBeInTheDocument()
  })

  it("blocks Add while a selected session has left the suggestions", async () => {
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    withdrawn = ["s-18-ha"]
    await act(() => client!.invalidateQueries())
    await waitFor(() => expect(within(dialog).queryByRole("rowheader", { name: /18 Sep/ })).toBeNull())
    // Nothing selected can be added: the count names what Add would send.
    const add = within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 0, n: "0" }) })
    expect(add).toHaveAttribute("aria-disabled", "true")
    await user.click(add)
    expect(sent("project_add_sessions")).toEqual([])
  })

  it("adds the selected sessions with the basis and decision revision each row was read at", async () => {
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    await user.click(within(dialog).getByRole("checkbox", { name: /19 Sep/ }))
    expect(within(dialog).getByRole("checkbox", { name: /20 Sep/ })).toHaveAttribute("aria-disabled", "true")
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 2, n: "2" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
    expect(sent("project_add_sessions")[0]!.args).toMatchObject({
      projectId: P,
      expectedRevision: 4,
      sessions: [
        { sessionId: "s-18-ha", expected: { groupingRevision: 1, calibrationGeneration: 2 }, decisionRevision: 3 },
        { sessionId: "s-19-oiii", expected: { groupingRevision: 1, calibrationGeneration: 2 }, decisionRevision: 3 },
      ],
    })
  })

  it("keeps a stale decision's Conflict beside Add with Retry and sends the revision each time", async () => {
    refuseAdd = true
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 1, n: "1" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(m.action_failure_conflict())
    expect(within(dialog).getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(within(dialog).getByRole("checkbox", { name: /18 Sep/ })).toBeChecked()
    expect((sent("project_add_sessions")[0]!.args as { sessions: { decisionRevision: number }[] }).sessions).toMatchObject([{ decisionRevision: 3 }])
    // Retry re-reads the picker: the next Add carries the revision of the row now shown, never the refused one.
    await waitFor(() => expect(within(dialog).getByRole("button", { name: m.verb_retry() })).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(2))
    expect((sent("project_add_sessions")[1]!.args as { sessions: { decisionRevision: number }[] }).sessions).toMatchObject([{ decisionRevision: 4 }])
  })

  it("adds a settled session without pointing of another Target, showing the Target note and Position unknown", async () => {
    withNewTarget = true
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    // The calibration-blocked unpointed session stays disabled; the settled one does not.
    expect(within(dialog).getByRole("checkbox", { name: /20 Sep/ })).toHaveAttribute("aria-disabled", "true")
    const row = (await within(dialog).findByRole("rowheader", { name: /22 Sep/ })).closest("tr")!
    expect(within(row).getByText(m.project_add_adds_target({ target: "M 31" }))).toBeInTheDocument()
    expect(within(row).getByText(m.project_search_position_unknown())).toBeInTheDocument()
    expect(within(row).queryByText(/0\.00/)).toBeNull()
    expect(within(row).getByText(new RegExp(m.project_framing_unknown()))).toBeInTheDocument()
    const box = within(dialog).getByRole("checkbox", { name: /22 Sep/ })
    expect(box).not.toHaveAttribute("aria-disabled", "true")
    await user.click(box)
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 1, n: "1" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
    expect(sent("project_add_sessions")[0]!.args).toMatchObject({
      sessions: [{ sessionId: "s-22-m31", expected: { groupingRevision: 1, calibrationGeneration: 2 }, targetId: "t-m31" }],
    })
  })

  it("opens with a compact filter bar and reveals the other filters behind More filters (F-27)", async () => {
    host()
    renderSessions()
    const { user, dialog } = await openPicker()
    expect(within(dialog).getByRole("button", { name: new RegExp(m.run_col_night()) })).toBeInTheDocument()
    expect(within(dialog).queryByRole("button", { name: new RegExp(m.home_column_location()) })).toBeNull()
    expect(within(dialog).queryByText(m.project_add_selection())).toBeNull()
    await user.click(within(dialog).getByRole("switch", { name: m.project_add_more_filters() }))
    expect(within(dialog).getByRole("button", { name: new RegExp(m.home_column_location()) })).toBeInTheDocument()
  })

  it("explains what Ready means and links to Sessions when nothing is ready (F-26)", async () => {
    host()
    withdrawn = library().map((f) => f.id)
    renderSessions()
    const user = userEvent.setup()
    await user.click(await screen.findByRole("button", { name: `${m.project_add_sessions()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
    expect(await within(dialog).findByText(m.project_add_none_hint())).toBeInTheDocument()
    expect(within(dialog).getByRole("link", { name: m.project_add_none_link() })).toHaveAttribute("href", "/sessions")
  })

  it("shows a failed picker read as an error with Retry, not as an empty list, and recovers on Retry", async () => {
    pickerFails = true
    host()
    renderSessions()
    const user = userEvent.setup()
    await user.click(await screen.findByRole("button", { name: `${m.project_add_sessions()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
    const retry = await within(dialog).findByRole("button", { name: m.verb_retry() })
    expect(within(dialog).queryByText(m.project_add_none())).toBeNull()
    pickerFails = false
    await user.click(retry)
    await within(dialog).findByRole("rowheader", { name: /18 Sep/ })
    expect(within(dialog).queryByRole("button", { name: m.verb_retry() })).toBeNull()
  })

  it("shows a failed session detail read as an error with Retry instead of dropping the row", async () => {
    detailFails = "s-19-oiii"
    host()
    renderSessions()
    const user = userEvent.setup()
    await user.click(await screen.findByRole("button", { name: `${m.project_add_sessions()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
    const retry = await within(dialog).findByRole("button", { name: m.verb_retry() })
    expect(within(dialog).queryByRole("rowheader")).toBeNull()
    detailFails = null
    await user.click(retry)
    await within(dialog).findByRole("rowheader", { name: /19 Sep/ })
  })

  it("offers neither Select matching nor Add while a detail read has failed, and both work after Retry", async () => {
    detailFails = "s-19-oiii"
    const { sent } = host()
    renderSessions()
    const user = userEvent.setup()
    await user.click(await screen.findByRole("button", { name: `${m.project_add_sessions()}…` }))
    const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
    const retry = await within(dialog).findByRole("button", { name: m.verb_retry() })
    const selectMatching = within(dialog).getByRole("button", { name: m.project_add_select_matching() })
    expect(selectMatching).toHaveAttribute("aria-disabled", "true")
    await user.click(selectMatching)
    const add = within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 0, n: "0" }) })
    expect(add).toHaveAttribute("aria-disabled", "true")
    await user.click(add)
    expect(sent("project_add_sessions")).toEqual([])
    detailFails = null
    await user.click(retry)
    await within(dialog).findByRole("rowheader", { name: /19 Sep/ })
    await user.click(within(dialog).getByRole("button", { name: m.project_add_select_matching() }))
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 4, n: "4" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
  })

  it("blocks Add for a selection made before a detail read failed, until Retry", async () => {
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    detailFails = "s-19-oiii"
    await act(() => client!.invalidateQueries())
    const retry = await within(dialog).findByRole("button", { name: m.verb_retry() })
    const add = within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 1, n: "1" }) })
    expect(add).toHaveAttribute("aria-disabled", "true")
    await user.click(add)
    expect(sent("project_add_sessions")).toEqual([])
    detailFails = null
    await user.click(retry)
    await within(dialog).findByRole("rowheader", { name: /19 Sep/ })
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 1, n: "1" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
  })

  it("sends nothing while a selected session's detail refetch is held, and sends it once the read lands (review r3)", async () => {
    const { sent } = host()
    renderSessions()
    const { user, dialog } = await openPicker()
    await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
    hold("s-18-ha")
    refetch("s-18-ha")
    await waitFor(() => expect(inflight.get("s-18-ha")).toBe(1))
    await flush()
    expect(selectMatchingButton(dialog)).toHaveAttribute("aria-disabled", "true")
    expect(addButton(dialog)).toHaveAttribute("aria-disabled", "true")
    await user.click(selectMatchingButton(dialog))
    await user.click(addButton(dialog))
    await flush()
    expect(sent("project_add_sessions")).toEqual([])
    release("s-18-ha")
    await waitFor(() => expect(addButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(within(dialog).getByRole("button", { name: m.project_add_confirm({ count: 1, n: "1" }) }))
    await waitFor(() => expect(sent("project_add_sessions")).toHaveLength(1))
    expect((sent("project_add_sessions")[0]!.args as { sessions: { sessionId: string }[] }).sessions.map((r) => r.sessionId)).toEqual(["s-18-ha"])
  })
})

type ReadState = "initial" | "refetch" | "held" | "error" | "success"
type PickerAct = "select-matching" | "select-all" | "add"
/** The session whose detail read the cases drive; `add` selects it and s-19-oiii first. */
const DETAIL = "s-18-ha"

/**
 * What an action sends once every read has settled. A held read comes back changed: the picker read at a new
 * basis revision, the session read retired, so that session can no longer be added.
 */
function expectedSend(act: PickerAct, filtered: boolean, detail: ReadState): string[] {
  const gone = detail === "held" ? [DETAIL] : []
  if (act === "add") return gone.length > 0 ? [] : [DETAIL, "s-19-oiii"]
  const ids = filtered ? ["s-19-oiii"] : ["s-12-off", DETAIL, "s-19-oiii", "s-21-esprit"]
  return ids.filter((id) => !gone.includes(id))
}

async function perform(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement, act: PickerAct) {
  if (act === "select-matching") await user.click(selectMatchingButton(dialog))
  if (act === "select-all") {
    const all = dialog.querySelector<HTMLElement>("thead [role=checkbox]")
    if (all) await user.click(all)
  }
  await user.click(addButton(dialog))
  await flush()
}

/** Each read state, each action and both filter states appear at least once; the state-by-state gate is in session-picker-model.test.ts. */
const CASES: { list: ReadState; detail: ReadState; filtered: boolean; act: PickerAct }[] = [
  { list: "initial", detail: "initial", filtered: false, act: "add" },
  { list: "initial", detail: "success", filtered: true, act: "select-all" },
  { list: "refetch", detail: "refetch", filtered: true, act: "add" },
  { list: "held", detail: "success", filtered: false, act: "select-matching" },
  { list: "success", detail: "held", filtered: false, act: "add" },
  { list: "success", detail: "held", filtered: true, act: "select-all" },
  { list: "error", detail: "success", filtered: false, act: "select-matching" },
  { list: "success", detail: "error", filtered: true, act: "add" },
  { list: "success", detail: "success", filtered: true, act: "select-matching" },
]

/**
 * Each action against the states of the picker read and of one session read (VSEL-FR-06, 09): initial (the
 * first read held open), refetch (a replacement read held open, then the same answer), held (a replacement
 * read held open, then a changed answer), error (a replacement read fails, then Retry) and success. Each
 * case acts while the read is in that state, then once it settles. Whatever Add sends must be in the last
 * picker read, at its basis, with both reads settled; while any read is in flight or failed it sends nothing.
 */
describe("Add sessions… across read states", { timeout: TEST_MS }, () => {
  it.each(CASES)("picker $list × session $detail × filter changed $filtered × $act sends only settled, visible sessions", async ({ list, detail, filtered, act }) => {
    host()
    const user = userEvent.setup({ pointerEventsCheck: 0 })
    if (list === "initial") hold("picker")
    if (detail === "initial") hold(DETAIL)
    const { sends, violations } = renderPicker()
    const dialog = await screen.findByRole("dialog", { name: m.project_add_sessions_title({ name: "NGC 7000 HOO" }) })
    // The session read starts once the picker read lands, so the first reads are acted on one at a time.
    for (const key of [...(list === "initial" ? ["picker"] : []), ...(detail === "initial" ? [DETAIL] : [])]) {
      await waitFor(() => expect(inflight.get(key)).toBe(1))
      await flush()
      await perform(user, dialog, act)
      expect(sends).toEqual([])
      release(key)
    }
    await within(dialog).findByRole("rowheader", { name: /18 Sep/ })
    await waitFor(() => expect(selectMatchingButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    if (act === "add") {
      await user.click(within(dialog).getByRole("checkbox", { name: /18 Sep/ }))
      await user.click(within(dialog).getByRole("checkbox", { name: /19 Sep/ }))
    }
    if (filtered) {
      await user.type(within(dialog).getByLabelText(m.project_col_session(), { selector: "input" }), "OIII")
      await waitFor(() => expect(within(dialog).queryByRole("rowheader", { name: /18 Sep/ })).toBeNull())
    }
    const later = ([["picker", list], [DETAIL, detail]] as const).filter(([, s]) => s === "refetch" || s === "held" || s === "error")
    if (later.length > 0) {
      for (const [key, s] of later) {
        if (s === "error") failing.add(key)
        else hold(key)
        if (s === "held" && key === "picker") listRevision += 1
        if (s === "held" && key === DETAIL) retired.add(DETAIL)
      }
      for (const [key] of later) refetch(key)
      await waitFor(() => {
        for (const [key, s] of later) {
          if (s === "error") expect(last.get(key)).toBe("error")
          else expect(inflight.get(key)).toBeGreaterThan(0)
        }
      })
      await flush()
      await perform(user, dialog, act)
      expect(sends).toEqual([])
      for (const [key, s] of later) {
        if (s === "error") failing.delete(key)
        else release(key)
      }
      if (later.some(([, s]) => s === "error")) await user.click(await within(dialog).findByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(later.every(([key]) => settledRead(key))).toBe(true))
      await flush()
      await waitFor(() => expect(selectMatchingButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    }
    const want = expectedSend(act, filtered, detail)
    await perform(user, dialog, act)
    if (want.length > 0) await waitFor(() => expect(sends).toHaveLength(1))
    expect(violations).toEqual([])
    expect(sends).toEqual(want.length > 0 ? [want] : [])
  })
})
