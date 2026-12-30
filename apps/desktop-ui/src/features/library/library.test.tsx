/**
 * The Library area (Home, Sessions, intake, Import) against the library IPC
 * as the webview sees it: every answer comes from a mocked
 * `__TAURI_INTERNALS__` host, so these cover the consumer-visible contract
 * (stale revisions, refusals, restart progress, the bytes a path carries,
 * removable devices), not the library itself.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type {
  Equipment,
  HomeDashboard_Serialize,
  ImportItem_Serialize,
  ImportOperation_Serialize,
  LibrarySession_Serialize,
  NativePathWire,
  RemovableDevice,
  SessionAdmission_Serialize,
  SessionBrowseQuery,
  Tonight_Serialize,
} from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import type { SessionReviewProps } from "@/app/shell-contract"
import { setLocale } from "@/app/preferences"
import { formatBytes, formatCount, formatList, formatNight } from "@/lib/format"
import { createAppRouter, importRoute } from "@/routes"
import { m } from "@/lib/i18n"
import { stringifySearch } from "@/lib/route-contract"
import { browseReply, withBrowse } from "@/test/browse-host"
import { AddToProjectDialog } from "./add-to-project"
import { HomePage } from "./home-page"
import { DuplicatesReviewPage } from "./duplicates-review"
import { ImportSheet } from "./import-sheet"
import { locationIngestion } from "./ingestions"
import { SESSION_PAGE } from "./queries"
import { SessionPage } from "./session-page"
import { SessionsPage } from "./sessions-page"
import { sessionLabel } from "@/components/domain/session-label"
import { deviceKind, deviceNote } from "./words"
import { EFFECTIVE, VALUES } from "@/test/plan-criteria"
import { SEED_CRITERIA } from "@/components/domain/plan-criteria"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
/** A mount point whose name is not UTF-8: the display text cannot rebuild these bytes. */
const RAW_ROOT: NativePathWire = { encoding: "unix-bytes", payload: [0x2f, 0x56, 0x6f, 0x6c, 0x2f, 0xff, 0xfe, 0x31], display: "/Vol/\ufffd\ufffd1" }

const CARD: RemovableDevice = { root: encode("/Volumes/Card-1"), name: "Card-1", layout: { layout: "asiair", matched: ["autorun_folder", "plan_folder"] } }
const NINA: RemovableDevice = { root: encode("/Volumes/NINA"), name: "NINA", layout: { layout: "nina", matched: ["light_folder", "flat_folder"] } }
const STICK: RemovableDevice = { root: RAW_ROOT, name: "STICK", layout: null }

function importOp(over: Partial<ImportOperation_Serialize> = {}): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: null,
    state: "previewed",
    revision: 3,
    items: [],
    destinations: [{ role: "captures", locationId: "loc-1", name: "Captures", path: encode("/Astro/Captures"), chosen: true, items: 2, bytes: 2048, freeBytes: 1 << 30, writability: { state: "writable" } }],
    summary: { ready: 2, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0 },
    sessions: [],
    receiving: [],
    splitLimits: { maxCentreOffsetArcmin: null, maxRotationDeg: null },
    splitOverridden: false,
    createdAt: "2026-10-29T10:00:00Z",
    updatedAt: "2026-10-29T10:00:00Z",
    settledAt: null,
    ...over,
  }
}

const SESSION_ID = "11111111-1111-1111-1111-111111111111"
const FINGERPRINT = { identity: { volume: { kind: "unix", device: 1 } as never, fileId: "7" }, sizeBytes: 100, modifiedNs: "1", contentSha256: null }

function librarySession(): LibrarySession_Serialize {
  const session = { id: SESSION_ID, key: "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300", groupingRevision: 4, decisionRevision: 7, assetIds: ["a1"], provisional: [], dateBasis: "date-loc-noon" }
  const candidate = { id: "t-ngc7000", designation: "NGC 7000", aliases: [], commonName: "North America Nebula", objectType: "HII", coordinates: null, provenance: { source: "user" as const }, providerId: null }
  return {
    detail: {
      summary: { session, locationIds: ["loc-1"], assetCount: 1, captureCount: 1, availability: "available", lastObservedAt: null, provisional: false, successors: [] },
      assets: [],
      members: [],
      associations: [],
      lineage: [],
    },
    targetAssessments: [{ candidate, state: "suggested", evidence: [{ kind: "alias", normalized: "ngc7000", agrees: true }], provenance: { source: "user" } }],
  } as unknown as LibrarySession_Serialize
}

/** The session with `targetId` confirmed at decision revision `decision`. */
function confirmedSession(targetId: string, designation: string, decision: number): LibrarySession_Serialize {
  const base = librarySession()
  const candidate = { ...base.targetAssessments[0]!.candidate, id: targetId, designation }
  return {
    ...base,
    detail: {
      ...base.detail,
      summary: { ...base.detail.summary, session: { ...base.detail.summary.session, decisionRevision: decision } },
      associations: [{ kind: "target", state: "confirmed", subjectId: targetId, provenance: { source: "user" } }],
    },
    targetAssessments: [{ ...base.targetAssessments[0]!, candidate, state: "confirmed" }],
  } as unknown as LibrarySession_Serialize
}

function admission(over: Partial<SessionAdmission_Serialize["intake"]> = {}): SessionAdmission_Serialize {
  const unresolved = { state: "unresolved" } as const
  return {
    intake: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 1, superseded: false, targetConfirmed: false, rigId: null, reviewFinished: false, unreviewedFrames: 3, changedFrames: 0, ...over },
    calibration: { sessionId: SESSION_ID, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
    health: { bias: "intact", dark: "intact", flat: "intact" },
    offline: [],
    blockers: [{ blocker: "not_ready", readiness: over.targetConfirmed ? "needs_review" : "needs_target" }],
  } as SessionAdmission_Serialize
}

/** A stand-in review body: the router injects the real one (features/review) at integration. */
function StandInReview({ sessionId, onFinished }: SessionReviewProps) {
  return (
    <button type="button" onClick={onFinished}>
      stand-in review of {sessionId}
    </button>
  )
}

const loose = (search: Record<string, unknown>) => search as Record<string, string>

/** An empty page behind the Import sheet: `/import` opens the sheet over the page the user was on. */
function Behind() {
  return <h1>behind</h1>
}

function renderAt(path: string) {
  const root = createRootRoute({
    component: () => (
      <>
        <Outlet />
        <ImportSheet />
      </>
    ),
  })
  const tree = root.addChildren([
    createRoute({ getParentRoute: () => root, path: "/", component: HomePage, validateSearch: loose }),
    createRoute({ getParentRoute: () => root, path: "/behind", component: Behind, validateSearch: loose }),
    importRoute(root, () => behind()),
    createRoute({ getParentRoute: () => root, path: "/sessions", component: () => <SessionsPage newProject={() => null} />, validateSearch: loose }),
    createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId", component: () => <SessionPage review={StandInReview} />, validateSearch: loose }),
    createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId/duplicates", component: DuplicatesReviewPage, validateSearch: loose }),
  ])
  // An import test starts on an empty page, so Home's own reads stay out of its host.
  const entries = path.startsWith("/import") ? ["/behind", path] : [path]
  const router = createRouter({ routeTree: tree, stringifySearch, history: createMemoryHistory({ initialEntries: entries, initialIndex: entries.length - 1 }) })
  function behind(): AnyRouter["state"]["resolvedLocation"] {
    return router.state.resolvedLocation
  }
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { router, user: userEvent.setup() }
}

const conflict = { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: 4, successors: [], window: null, correction: null }

const savedRig = (id: string, name: string): Equipment => ({
  id,
  name,
  camera: null,
  telescope: null,
  focalLengthMm: null,
  pixelSizeUm: null,
  sensorWidthPx: null,
  sensorHeightPx: null,
  colorKind: null,
  decisionRevision: 1,
  state: "confirmed",
  provenance: { source: "user" },
})
/** `library_list_equipment` answers by name. */
const SAVED_RIGS = [savedRig("rig-esprit", "Esprit 100"), savedRig("rig-redcat", "RedCat 51")]

/** A session whose headers suggest RedCat 51, read at `decisionRevision`. */
function rigSession(decisionRevision = 7): LibrarySession_Serialize {
  const read = librarySession()
  read.detail.summary.session.decisionRevision = decisionRevision
  read.detail.associations = [{ sessionId: SESSION_ID, kind: "equipment", subjectId: "rig-redcat", state: "suggested" } as never]
  return read
}

/** Intake with its Target confirmed and its rig still to confirm. */
function rigStep(): SessionAdmission_Serialize {
  return { ...admission({ targetConfirmed: true }), blockers: [{ blocker: "not_ready", readiness: "needs_rig" }] } as SessionAdmission_Serialize
}

/** Opens the rig picker and picks `name`. */
async function pickRig(user: ReturnType<typeof userEvent.setup>, name: string) {
  const input = await screen.findByRole("combobox", { name: m.session_choose_a_rig() })
  await waitFor(() => expect(input).toHaveValue("RedCat 51"))
  await user.click(input)
  await user.keyboard("{ArrowDown}")
  const listbox = await screen.findByRole("listbox")
  // The headers' rig comes first, as Suggested; every other saved rig follows.
  expect(within(listbox).getAllByRole("option").map((o) => o.textContent)).toEqual(["RedCat 51", "Esprit 100"])
  await user.click(within(listbox).getByRole("option", { name }))
  await waitFor(() => expect(input).toHaveValue(name))
}

const confirmRigButton = () => screen.getByRole("button", { name: new RegExp(`^(${m.session_confirm_rig()}|${m.verb_retry()})$`) })

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

/** A mocked host whose `library_sessions_browse` is answered from the test's `library_list_sessions` (test/browse-host.ts). */
function mockHost(answer: (command: string, args?: unknown) => unknown) {
  mockIPC((command, args) => withBrowse(answer)(command, args) as never)
}

/** A mocked host that also records event listeners, so a test can emit what the library host emits. */
function eventHost(answer: (command: string, args: Record<string, unknown>) => unknown) {
  const listeners = new Map<number, string>()
  const calls: string[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") {
      listeners.set(fields.handler as number, fields.event as string)
      return fields.handler
    }
    if (command === "plugin:event|unlisten") return null
    calls.push(command)
    return withBrowse((c, a) => answer(c, (a ?? {}) as Record<string, unknown>))(command, fields)
  })
  const internals = () => (window as unknown as { __TAURI_INTERNALS__: { runCallback: (id: number, data: unknown) => void } }).__TAURI_INTERNALS__
  return {
    calls,
    listening: (event: string) => [...listeners.values()].includes(event),
    emit(event: string, payload: unknown) {
      for (const [id, name] of listeners) if (name === event) internals().runCallback(id, { event, id, payload })
    },
  }
}

const PERSISTENCE = { ...conflict, code: "persistence_failure", retry: "retry", currentRevision: null }

describe("Removable devices (STO-IMP-FR-10)", () => {
  it("names each recognised layout with every marker found, and a generic device as USB device", () => {
    expect(deviceKind(m, CARD)).toBe(m.import_layout_asiair())
    expect(deviceNote(m, CARD)).toBe(m.import_device_found({ markers: formatList([m.import_marker_autorun(), m.import_marker_plan()]) }))
    expect(deviceKind(m, NINA)).toBe(m.import_layout_nina())
    expect(deviceKind(m, STICK)).toBe(m.import_usb_device())
    expect(deviceNote(m, STICK)).toBeNull()
  })

  it("lists connected devices without a folder pick and drops one when the import_devices event reports it removed", async () => {
    let devices: RemovableDevice[] = [CARD, STICK]
    const listeners = new Map<number, string>()
    mockHost((command, args) => {
      const fields = (args ?? {}) as { handler?: number; event?: string }
      if (command === "plugin:event|listen") {
        listeners.set(fields.handler!, fields.event!)
        return fields.handler
      }
      if (command === "import_devices_list") return devices
      if (command === "import_sources_list") return []
      return null
    })
    const emit = (event: string, payload: unknown) => {
      const internals = (window as unknown as { __TAURI_INTERNALS__: { runCallback: (id: number, data: unknown) => void } }).__TAURI_INTERNALS__
      for (const [id, name] of listeners) if (name === event) internals.runCallback(id, { event, id, payload })
    }
    renderAt("/import")
    expect(await screen.findByText("Card-1")).toBeInTheDocument()
    expect(screen.getByText(m.import_layout_asiair())).toBeInTheDocument()
    expect(screen.getByText(deviceNote(m, CARD)!)).toBeInTheDocument()
    expect(screen.getByText(m.import_usb_device())).toBeInTheDocument()
    await waitFor(() => expect([...listeners.values()]).toContain("import_devices"))
    devices = [STICK]
    act(() => emit("import_devices", devices))
    await waitFor(() => expect(screen.queryByText("Card-1")).toBeNull())
    expect(screen.getByText("STICK")).toBeInTheDocument()
  })

  it("previews a device at its root's exact bytes, never a path rebuilt from its display text", async () => {
    const previewed: unknown[] = []
    mockHost((command, args) => {
      if (command === "import_devices_list") return [STICK]
      if (command === "import_sources_list") return []
      if (command === "import_preview") {
        previewed.push((args as { source: unknown }).source)
        return importOp({ sourcePath: RAW_ROOT })
      }
      if (command === "import_status") return importOp({ sourcePath: RAW_ROOT })
      return null
    })
    const { user } = renderAt("/import")
    const row = (await screen.findByText("STICK")).closest("tr")!
    await user.click(within(row).getByRole("button", { name: m.import_use_source() }))
    await user.click(screen.getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(previewed).toHaveLength(1))
    expect(previewed[0]).toEqual({ kind: "folder", path: RAW_ROOT })
    expect((previewed[0] as { path: NativePathWire }).path.payload).toEqual([0x2f, 0x56, 0x6f, 0x6c, 0x2f, 0xff, 0xfe, 0x31])
  })

  it("adds an existing library folder as a Captures location, with no Copy or Move and no preview", async () => {
    const calls: { command: string; args: unknown }[] = []
    mockHost((command, args) => {
      calls.push({ command, args })
      if (command === "import_devices_list") return []
      if (command === "import_sources_list") return []
      if (command === "library_pick_folder") return encode("/Volumes/T7/Archive-2025")
      if (command === "library_register_location") return { id: "loc-9" }
      if (command === "library_start_scan") return { id: "scan-1" }
      return null
    })
    const { user } = renderAt("/import")
    const section = (await screen.findByRole("heading", { name: "Add existing library folder" })).closest("section")!
    expect(screen.queryByText(m.import_copy())).toBeNull()
    await user.click(within(section).getByRole("button", { name: "Choose library folder…" }))
    expect(await within(section).findByDisplayValue("Archive-2025")).toBeInTheDocument()
    await user.click(within(section).getByRole("button", { name: "Add and index" }))
    await waitFor(() => expect(calls.some((c) => c.command === "library_register_location")).toBe(true))
    const register = calls.find((c) => c.command === "library_register_location")!
    expect(register.args).toMatchObject({ displayName: "Archive-2025", role: "captures" })
    expect(calls.some((c) => c.command === "import_preview")).toBe(false)
    await waitFor(() => expect(calls.filter((c) => c.command === "library_start_scan").map((c) => c.args)).toEqual([{ locationId: "loc-9" }]))
    expect(await within(section).findByRole("status")).toHaveTextContent("Archive-2025")
  })

  it("shows a refused scan start after registering, without offering to register again", async () => {
    const calls: string[] = []
    mockHost((command) => {
      calls.push(command)
      if (command === "import_devices_list") return []
      if (command === "import_sources_list") return []
      if (command === "library_pick_folder") return encode("/Volumes/T7/Archive-2025")
      if (command === "library_register_location") return { id: "loc-9" }
      if (command === "library_start_scan") throw PERSISTENCE
      return null
    })
    const { user } = renderAt("/import")
    const section = (await screen.findByRole("heading", { name: "Add existing library folder" })).closest("section")!
    await user.click(within(section).getByRole("button", { name: "Choose library folder…" }))
    await user.click(await within(section).findByRole("button", { name: "Add and index" }))
    expect(await within(section).findByRole("alert")).toBeInTheDocument()
    expect(within(section).queryByRole("button", { name: "Add and index" })).toBeNull()
    expect(calls.filter((c) => c === "library_register_location")).toHaveLength(1)
  })

  it("explains an exFAT refusal of Add library folder and offers Import from that folder instead (astro_plan-lly9a)", async () => {
    const NO_FOLDER_ID = { ...conflict, code: "identity_conflict", retry: "review", currentRevision: null, identityReason: "no_stable_folder_id" }
    mockHost((command) => {
      if (command === "import_devices_list") return []
      if (command === "import_sources_list") return []
      if (command === "library_pick_folder") return encode("/Volumes/T7/Archive-2025")
      if (command === "library_register_location") throw NO_FOLDER_ID
      return null
    })
    const { user } = renderAt("/import")
    const section = (await screen.findByRole("heading", { name: "Add existing library folder" })).closest("section")!
    await user.click(within(section).getByRole("button", { name: "Choose library folder…" }))
    await user.click(await within(section).findByRole("button", { name: "Add and index" }))
    expect(await screen.findByText(m.action_failure_no_stable_folder_id())).toBeInTheDocument()
    await user.click(await within(section).findByRole("button", { name: m.import_instead_of_library_folder() }))
    const chooseFolder = screen.getByRole("heading", { name: m.import_choose_folder_title() }).closest("section")!
    expect(await within(chooseFolder).findByText(m.import_chosen_folder())).toBeInTheDocument()
  })

  it("reads a saved source on a pulled card as Offline and blocks Preview, then Online again once it is back (STO-IMP-AC-15)", async () => {
    let mounted = true
    const saved = () => [{ id: "src-1", name: "Card-1 source", path: encode("/Volumes/Card-1"), lastImportedAt: null, createdAt: "2026-10-01T00:00:00Z", availability: mounted ? "available" : "offline" }]
    const host = eventHost((command) => {
      if (command === "import_devices_list") return mounted ? [CARD] : []
      if (command === "import_sources_list") return saved()
      return null
    })
    const { user } = renderAt("/import")
    const row = (await screen.findByText("Card-1 source")).closest("tr")!
    await user.click(within(row).getByRole("button", { name: m.import_use_source() }))
    const preview = () => screen.getByRole("button", { name: m.stepflow_proceed() })
    await waitFor(() => expect(preview()).not.toHaveAttribute("aria-disabled", "true"))
    await waitFor(() => expect(host.listening("import_devices")).toBe(true))
    mounted = false
    act(() => host.emit("import_devices", []))
    expect(await within(screen.getByText("Card-1 source").closest("tr")!).findByText(m.status_offline())).toBeInTheDocument()
    await waitFor(() => expect(preview()).toHaveAttribute("aria-disabled", "true"))
    mounted = true
    act(() => host.emit("import_devices", [CARD]))
    expect(await within(screen.getByText("Card-1 source").closest("tr")!).findByText(m.status_online())).toBeInTheDocument()
    await waitFor(() => expect(preview()).not.toHaveAttribute("aria-disabled", "true"))
  })
})

describe("Import", () => {
  it("shows hashing progress before Preview returns, keeps the count a dropped source cut off, and counts again on Check again (STO-IMP-FR-06)", async () => {
    const pending = (): { promise: Promise<unknown>; resolve: (value: unknown) => void } => {
      let resolve: (value: unknown) => void = () => {}
      const promise = new Promise<unknown>((done) => {
        resolve = done
      })
      return { promise, resolve }
    }
    const preview = pending()
    const recheck = pending()
    let status = importOp({ sourceAvailability: "offline" })
    const host = eventHost((command) => {
      if (command === "import_devices_list") return [CARD]
      if (command === "import_sources_list") return []
      if (command === "import_preview") return preview.promise
      if (command === "import_recheck") return recheck.promise
      if (command === "import_status") return status
      return null
    })
    const progress = (importId: string | null, hashed: number, hashedBytes: number) => ({ importId, path: encode(`/Volumes/Card-1/light_00${hashed}.fits`), hashed, total: 3, hashedBytes, totalBytes: 17280 })
    const line = (hashed: number, stopped = false) =>
      (stopped ? m.import_hashing_stopped({ done: formatCount(hashed), total: formatCount(3) }) : m.operation_progress_count({ done: formatCount(hashed), total: formatCount(3), unit: m.op_unit_files() }).trim())
    const { user } = renderAt("/import")
    const row = (await screen.findByText("Card-1")).closest("tr")!
    await user.click(within(row).getByRole("button", { name: m.import_use_source() }))
    await waitFor(() => expect(host.listening("import_hashing")).toBe(true))
    await user.click(screen.getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(host.calls).toContain("import_preview"))

    // Before the first file is hashed there is no total: indeterminate, with the elapsed time.
    expect(screen.getByText(m.status_verifying())).toBeInTheDocument()
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBeNull()
    act(() => host.emit("import_hashing", progress(null, 1, 5760)))
    expect(await screen.findByText(line(1))).toBeInTheDocument()
    act(() => host.emit("import_hashing", progress("another-import", 3, 17280)))
    act(() => host.emit("import_hashing", progress(null, 2, 11520)))
    expect(await screen.findByText(line(2))).toBeInTheDocument()

    // The share drops after the second file: Preview returns with the source offline and the cut-off count stays.
    await act(async () => preview.resolve(status))
    expect(await screen.findByText(m.import_source_disconnected({ name: "/Volumes/Card-1" }))).toBeInTheDocument()
    expect(screen.getByText(line(2, true))).toBeInTheDocument()

    // Remounted: Check again reads every file again and counts from the start.
    status = importOp({ revision: 4 })
    await user.click(screen.getByRole("button", { name: m.apps_check_again() }))
    await waitFor(() => expect(host.calls).toContain("import_recheck"))
    expect(screen.queryByText(line(2, true))).toBeNull()
    act(() => host.emit("import_hashing", progress("imp-1", 1, 5760)))
    expect(await screen.findByText(line(1))).toBeInTheDocument()
    await act(async () => recheck.resolve(status))
    await waitFor(() => expect(screen.queryByText(line(1))).toBeNull())
  })

  it("reads the import again when Check again finds the source offline, and the next Check again names the revision it read (STO-IMP-FR-06)", async () => {
    let reads = 0
    const rechecks: unknown[] = []
    mockIPC((command, args) => {
      if (command === "import_status") {
        reads += 1
        return importOp({ revision: reads === 1 ? 3 : 4 })
      }
      if (command === "import_recheck") {
        rechecks.push(args)
        throw { ...conflict, code: "source_unavailable", retry: "retry" }
      }
      return null
    })
    const { user } = renderAt("/import?import=imp-1&step=review")
    await user.click(await screen.findByRole("button", { name: m.apps_check_again() }))
    await waitFor(() => expect(rechecks).toHaveLength(1))
    await waitFor(() => expect(reads).toBeGreaterThan(1))
    await user.click(screen.getByRole("button", { name: m.apps_check_again() }))
    await waitFor(() => expect(rechecks).toHaveLength(2))
    expect(rechecks.map((call) => (call as { expectedRevision: number }).expectedRevision)).toEqual([3, 4])
  })

  it("refuses a start on a stale preview, re-reads the import and keeps the chosen mode", async () => {
    let reads = 0
    const started: unknown[] = []
    mockHost((command, args) => {
      if (command === "import_status") {
        reads += 1
        return importOp({ revision: reads === 1 ? 3 : 4 })
      }
      if (command === "import_start") {
        started.push(args)
        throw conflict
      }
      return null
    })
    const { user } = renderAt("/import?import=imp-1&step=review")
    await user.click(await screen.findByRole("button", { name: m.import_move() }))
    await user.click(screen.getByRole("button", { name: new RegExp(`^${m.import_import_frames({ count: 2, frames: "2" })}`) }))
    const dialog = await screen.findByRole("alertdialog")
    expect(within(dialog).getByText(m.import_move_trashes_sources({ count: "2" }), { exact: false })).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.import_move() }))
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(started).toEqual([{ id: "imp-1", expectedRevision: 3, mode: "move" }])
    await waitFor(() => expect(reads).toBeGreaterThan(1))
    expect(screen.getByRole("button", { name: m.import_move() })).toHaveAttribute("aria-pressed", "true")
  })

  it("shows the destination of each file with the naming tokens it left out (STO-IMP-FR-07)", async () => {
    const item = (seq: number, file: string, into: string, omitted?: string[]): ImportItem_Serialize => ({
      seq,
      sourcePath: encode(`/Volumes/Card-1/${file}`),
      relativePath: encode(file),
      sizeBytes: 1024,
      sha256: null,
      imageType: "LIGHT",
      classification: "light",
      userType: null,
      excluded: false,
      role: "captures",
      destinationLocationId: "loc-1",
      destinationPath: encode(into),
      fallbacks: [],
      omitted: omitted ?? [],
      framingLabel: null, targetChoice: null, cameraChoice: null, camera: null, calibrationChoice: [], repinOptIns: [], answerRefusals: [], targetId: null,
      rig: null,
      unknownFilter: null,
      phase: "ready",
      duplicate: null,
      block: null,
      reason: null,
      landed: false,
      indexed: false,
    })
    mockHost((command) =>
      command === "import_status"
        ? importOp({ items: [item(1, "a.fits", "M42/Ha/a.fits", []), item(2, "b.fits", "M42/b.fits", ["filter"]), item(3, "c.fits", "M42/c.fits")] })
        : null,
    )
    renderAt("/import?import=imp-1&step=review")
    const files = await screen.findByRole("table", { name: m.import_column_files() })
    const leftOut = m.naming_left_out_tokens({ tokens: "filter" })
    const row = (file: string) => within(files).getByRole("row", { name: new RegExp(file.replace(".", "\\.")) })
    expect(row("b.fits")).toHaveTextContent(`M42/b.fits · ${leftOut}`)
    // A file that left nothing out, and a record from before the field, show the path alone.
    expect(row("a.fits")).toHaveTextContent("M42/Ha/a.fits")
    expect(row("a.fits")).not.toHaveTextContent(m.naming_left_out_tokens({ tokens: "" }).trim())
    expect(row("c.fits")).not.toHaveTextContent(m.naming_left_out_tokens({ tokens: "" }).trim())
  })

  it("names the left-out tokens on a row held because its template names no folder (STO-IMP-FR-07)", async () => {
    const held: ImportItem_Serialize = {
      seq: 1,
      sourcePath: encode("/Volumes/Card-1/d.fits"),
      relativePath: encode("d.fits"),
      sizeBytes: 1024,
      sha256: null,
      imageType: "LIGHT",
      classification: "light",
      userType: null,
      excluded: false,
      role: "captures",
      destinationLocationId: "loc-1",
      destinationPath: null,
      fallbacks: [],
      omitted: ["filter", "gain"],
      framingLabel: null, targetChoice: null, cameraChoice: null, camera: null, calibrationChoice: [], repinOptIns: [], answerRefusals: [], targetId: null,
      rig: null,
      unknownFilter: null,
      phase: "blocked",
      duplicate: null,
      block: { kind: "naming", detail: "naming template for light: no value for filter, gain, so the template names no folder" },
      reason: null,
      landed: false,
      indexed: false,
    }
    mockHost((command) => (command === "import_status" ? importOp({ items: [held] }) : null))
    renderAt("/import?import=imp-1&step=review")
    const files = await screen.findByRole("table", { name: m.import_column_files() })
    const row = within(files).getByRole("row", { name: /d\.fits/ })
    expect(row).toHaveTextContent(m.naming_left_out_tokens({ tokens: "filter, gain" }))
    expect(row).toHaveTextContent(m.import_block_naming())
  })

  it("keeps the flow and the chosen mode when a re-read fails, with Retry beside it", async () => {
    let reads = 0
    mockHost((command) => {
      if (command === "import_status") {
        reads += 1
        if (reads > 1) throw PERSISTENCE
        return importOp()
      }
      if (command === "import_start") throw conflict
      return null
    })
    const { user } = renderAt("/import?import=imp-1&step=review")
    await user.click(await screen.findByRole("button", { name: m.import_move() }))
    await user.click(screen.getByRole("button", { name: new RegExp(`^${m.import_import_frames({ count: 2, frames: "2" })}`) }))
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.import_move() }))
    expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
    // Retry sits beside the failed re-read (the dialog's refused start offers its own too).
    expect(screen.getByText("PlateVault couldn't read this from the library.").closest("[role=alert], div")?.parentElement).toContainElement(screen.getAllByRole("button", { name: m.verb_retry() })[0]!)
    expect(screen.getByRole("button", { name: m.import_move() })).toHaveAttribute("aria-pressed", "true")
    // The refused start stays the dialog's action, as Retry at the revision read again.
    expect(document.querySelector("[data-dialog-action]")).toHaveTextContent(m.verb_retry())
  })

  it("opens a settled import on the step its link asks for", async () => {
    mockHost((command) => (command === "import_status" ? importOp({ state: "settled", mode: "copy", summary: { ...importOp().summary, ready: 0, imported: 2 } }) : null))
    renderAt("/import?import=imp-1&step=review")
    // Review's mode choice is on screen, read-only; Run's outcome is not.
    expect(await screen.findByRole("button", { name: m.import_copy() })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.import_show_in_sessions() })).toBeNull()
  })

  it("after a restart reads where the running import stands, then settles from its durable status", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    try {
      let reads = 0
      mockHost((command) => {
        if (command !== "import_status") return null
        reads += 1
        const running = importOp({ state: "running", mode: "copy", summary: { ...importOp().summary, ready: 0, imported: 1, pending: 3 } })
        return reads === 1 ? running : importOp({ state: "settled", mode: "copy", summary: { ...importOp().summary, ready: 0, imported: 4 } })
      })
      renderAt("/import?import=imp-1&step=run")
      expect(await screen.findByText(m.operation_progress_count({ done: "1", total: "4", unit: m.op_unit_files() }).trim())).toBeInTheDocument()
      // The running import is re-read every second; the next read finds it settled.
      await act(() => vi.advanceTimersByTimeAsync(1000))
      expect(await screen.findByRole("button", { name: m.import_show_in_sessions() })).toBeInTheDocument()
      expect(screen.queryByText(m.operation_progress_count({ done: "1", total: "4", unit: m.op_unit_files() }).trim())).toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  describe("step labels show progress only (pj9t5)", () => {
    const strip = async () => within(await screen.findByRole("dialog", { name: m.import_flow_title() })).getByRole("navigation", { name: m.stepflow_steps() })
    const item = (nav: HTMLElement, label: string) => within(nav).getByText(label).closest<HTMLElement>("[data-step]")!
    const dialogs = () => screen.getAllByRole("dialog")

    it("on a new import, clicking a later step's label opens nothing and keeps Source on screen", async () => {
      mockHost((command) => {
        if (command === "import_devices_list") return [CARD]
        if (command === "import_sources_list") return []
        return null
      })
      const { user } = renderAt("/import")
      expect(await screen.findByText("Card-1")).toBeInTheDocument()
      const nav = await strip()
      expect(item(nav, m.import_step_source())).toHaveAttribute("aria-current", "step")
      for (const label of [m.import_step_source(), m.import_preview(), m.import_flow_title()]) {
        await user.click(item(nav, label))
        expect(dialogs()).toHaveLength(1)
        expect(screen.getByText("Card-1")).toBeInTheDocument()
      }
      // A step not reached yet is text, not a control: no fake button for a step with nothing to show.
      for (const label of [m.import_preview(), m.import_flow_title()]) expect(item(nav, label).tagName).not.toBe("BUTTON")
    })

    it("on a previewed import, a done step's label shows it inside the same dialog, and a later one opens nothing", async () => {
      mockHost((command) => {
        if (command === "import_devices_list") return [CARD]
        if (command === "import_sources_list") return []
        if (command === "import_status") return importOp()
        return null
      })
      const { user } = renderAt("/import?import=imp-1")
      expect(await screen.findByRole("button", { name: m.import_move() })).toBeInTheDocument()
      const nav = await strip()
      expect(item(nav, m.import_preview())).toHaveAttribute("aria-current", "step")
      await user.click(item(nav, m.import_flow_title()))
      expect(dialogs()).toHaveLength(1)
      expect(screen.getByRole("button", { name: m.import_move() })).toBeInTheDocument()
      expect(item(nav, m.import_flow_title()).tagName).not.toBe("BUTTON")
      // Source is done: its label is a button that shows it read-only, in the same dialog.
      const source = item(nav, m.import_step_source())
      expect(source.tagName).toBe("BUTTON")
      await user.click(source)
      expect(dialogs()).toHaveLength(1)
      expect(await screen.findByText("Card-1")).toBeInTheDocument()
      // Source shows by its fill; only the flow's real current step, Preview, carries aria-current.
      expect(source).not.toHaveAttribute("aria-current")
      expect(nav.querySelectorAll("[aria-current]")).toHaveLength(1)
      expect(item(nav, m.import_preview())).toHaveAttribute("aria-current", "step")
    })

    it("on a saved import still loading, a later step's label opens nothing, and the arrived record keeps Preview on screen", async () => {
      let release: () => void = () => {}
      const arrived = new Promise<void>((resolve) => {
        release = resolve
      })
      mockHost(async (command) => {
        if (command === "import_devices_list") return [CARD]
        if (command === "import_sources_list") return []
        if (command === "import_status") {
          await arrived
          return importOp()
        }
        return null
      })
      const { user } = renderAt("/import?import=imp-1")
      const nav = await strip()
      expect(item(nav, m.import_preview())).toHaveAttribute("aria-current", "step")
      // Import is not reached: while the read is open it is text, and clicking it shows nothing.
      expect(item(nav, m.import_flow_title()).tagName).not.toBe("BUTTON")
      await user.click(item(nav, m.import_flow_title()))
      expect(dialogs()).toHaveLength(1)
      release()
      expect(await screen.findByRole("button", { name: m.import_move() })).toBeInTheDocument()
      expect(dialogs()).toHaveLength(1)
      expect(item(nav, m.import_preview())).toHaveAttribute("aria-current", "step")
      expect(item(nav, m.import_flow_title()).tagName).not.toBe("BUTTON")
    })
  })
})

describe("Session detail last observed vs verified (J19 S12, LIB-FR-07/09)", () => {
  const withSummary = (over: object) => {
    const base = librarySession()
    return { ...base, detail: { ...base.detail, summary: { ...base.detail.summary, ...over } } } as LibrarySession_Serialize
  }

  it("labels an offline session's values as last observed", async () => {
    mockHost((command) => (command === "library_session" ? withSummary({ availability: "offline", lastObservedAt: "2026-09-18T21:00:00Z" }) : command === "pix_session_intake" ? admission() : null))
    renderAt(`/sessions/${SESSION_ID}`)
    expect(await screen.findByText("Showing last-observed values")).toBeInTheDocument()
    expect(screen.getByText(/^Last observed .*2026.*$/)).toBeInTheDocument()
    expect(screen.queryByText("The folder is readable now")).toBeNull()
  })

  it("labels a readable session's values as verified", async () => {
    mockHost((command) => (command === "library_session" ? librarySession() : command === "pix_session_intake" ? admission() : null))
    renderAt(`/sessions/${SESSION_ID}`)
    expect(await screen.findByText("The folder is readable now")).toBeInTheDocument()
    expect(screen.queryByText("Showing last-observed values")).toBeNull()
  })

  it("never calls a Trashed session's folder readable now", async () => {
    mockHost((command) => (command === "library_session" ? withSummary({ availability: "trashed", lastObservedAt: "2026-09-18T21:00:00Z" }) : command === "pix_session_intake" ? admission() : null))
    renderAt(`/sessions/${SESSION_ID}`)
    expect(await screen.findByText(/^Last observed .*2026.*$/)).toBeInTheDocument()
    expect(screen.queryByText("The folder is readable now")).toBeNull()
  })

  it("labels folder access, not quality, for an Available session with changed content", async () => {
    mockHost((command) => (command === "library_session" ? withSummary({ availability: "available" }) : command === "pix_session_intake" ? admission({ changedFrames: 2 }) : null))
    renderAt(`/sessions/${SESSION_ID}`)
    expect(await screen.findByText("Folder access")).toBeInTheDocument()
    expect(screen.getByText("The folder is readable now")).toBeInTheDocument()
    expect(screen.queryByText("Metadata and quality")).toBeNull()
    expect(screen.queryByText(/Verified/)).toBeNull()
  })
})

describe("Session page notes and Edit", () => {
  it("shows the notes and saves name and notes at the session's decision revision", async () => {
    const saved: unknown[] = []
    const read = librarySession()
    read.detail.summary.session.notes = "Thin cloud after 02:00"
    mockIPC((command, args) => {
      if (command === "library_session") return read
      if (command === "pix_session_intake") return admission()
      if (command === "library_session_update") {
        saved.push(args)
        return read.detail.summary.session
      }
      return null
    })
    const { user } = renderAt(`/sessions/${SESSION_ID}`)
    const notes = (await screen.findByText("Thin cloud after 02:00")).closest("section")!
    expect(within(notes).getByRole("heading", { name: m.newproject_notes() })).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.session_label() }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_edit()}`) }))
    const dialog = await screen.findByRole("dialog")
    await user.type(within(dialog).getByRole("textbox", { name: m.newproject_field_name() }), "Night one")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(saved).toEqual([{ sessionId: SESSION_ID, expectedDecisionRevision: 7, name: "Night one", notes: "Thin cloud after 02:00" }]))
  })
})

describe("Sessions docked detail (063 FR-028, J04 S4)", () => {
  const meta = (over: Record<string, unknown> = {}) => ({
    raw: {}, imageType: "light", filter: "Ha", object: null, camera: "ASI2600MM", cameraId: null, telescope: null, exposureSeconds: 300, gain: null, offset: null, binningX: 2, binningY: 2, width: null, height: null, readoutMode: null,
    setTemperatureC: null, measuredTemperatureC: -10, dateObs: null, dateLocal: null, siteLongitudeDeg: null, siteLatitudeDeg: null, raDeg: null, decDeg: null, wcsRaDeg: null, wcsDecDeg: null, skyRotationDeg: null, mechanicalRotationDeg: null, focalLengthMm: null, pixelSizeUm: null,
    ...over,
  })
  /** One session of two 300 s frames, its camera corrected on one frame, no gain in any header. */
  function docked(): LibrarySession_Serialize {
    const read = librarySession()
    read.detail.summary.captureCount = 2
    read.detail.summary.session.notes = "Thin cloud after 02:00"
    read.detail.assets = [
      { id: "a1", effective: meta(), observed: meta() },
      { id: "a2", effective: meta(), observed: meta({ camera: "ZWO ASI2600MM" }) },
    ] as never
    return read
  }
  const WRITES = /update|correct|apply|archive|add|associate|confirm/
  function host(read: LibrarySession_Serialize, commands: string[], update?: (args: Record<string, unknown>) => unknown, shell?: (command: string, args: unknown) => unknown) {
    // The Sessions list reads `library_sessions_browse`, answered from `library_list_sessions` (test/browse-host.ts).
    mockIPC(withBrowse((command, args) => {
      commands.push(command)
      if (command === "library_list_sessions") return [read.detail.summary]
      if (command === "library_session_filter_counts") return { needsTarget: 1, notInAnyProject: 1, needsCalibration: 0 }
      if (command === "library_session") return read
      if (command === "pix_session_intake") return admission()
      if (command === "library_session_update" && update) return update(args as Record<string, unknown>)
      return shell ? shell(command, args) : null
    }) as never)
  }
  async function openRow(user: ReturnType<typeof userEvent.setup>, read: LibrarySession_Serialize) {
    const label = sessionLabel(m, read.detail.summary.session)
    await user.click(await within(await screen.findByRole("table")).findByText(label))
    return screen.findByRole("complementary", { name: label })
  }
  beforeAll(() => localStorage.removeItem("platevault.dock.sessions"))

  it("a row click docks the detail beside the list, keeps its pin per page, and closing writes nothing", async () => {
    const commands: string[] = []
    const read = docked()
    host(read, commands)
    const { user, router } = renderAt("/sessions")
    const panel = await openRow(user, read)
    const label = sessionLabel(m, read.detail.summary.session)
    expect(router.state.location.pathname).toBe("/sessions")
    expect(router.state.location.search).toMatchObject({ open: SESSION_ID })
    expect(within(panel).getByRole("table", { name: label })).toBeInTheDocument()
    const sessions = screen.getByRole("table", { name: (name) => name.startsWith(m.sessions_table_label({ filter: "" }).trim()) })
    expect(panel.contains(sessions)).toBe(false)
    expect(panel).toHaveAttribute("data-detail-panel", "bottom")
    await user.click(within(panel).getByRole("button", { name: m.display_menu_label() }))
    await user.click(await screen.findByRole("menuitemradio", { name: m.dock_right() }))
    await waitFor(() => expect(JSON.parse(localStorage.getItem("platevault.dock.sessions") ?? "{}")).toMatchObject({ pin: "side" }))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("complementary")).toBeNull())
    expect(router.state.location.pathname).toBe("/sessions")
    expect(router.state.location.search).not.toHaveProperty("open")
    expect(commands.filter((c) => WRITES.test(c))).toEqual([])
  })

  describe("in the production route tree, where search is strict", () => {
    const scrollIntoView = Element.prototype.scrollIntoView
    beforeAll(() => {
      Element.prototype.scrollIntoView = () => {}
    })
    afterAll(() => {
      Element.prototype.scrollIntoView = scrollIntoView
    })
    /** What the shell's status bar reads around the page: no locations, no issues. */
    const shellReads = (command: string): unknown => (command === "library_list_locations" ? [] : command === "library_issues" ? { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] } : command === "plugin:event|listen" ? 0 : null)
    function renderStrict(url: string) {
      const router = createAppRouter(createMemoryHistory({ initialEntries: [url] }))
      render(<AppRoot router={router} client={createQueryClient()} />)
      return { router, user: userEvent.setup() }
    }

    it("a row click keeps `open` in the URL and docks the detail, and Escape closes it", async () => {
      const read = docked()
      host(read, [], undefined, shellReads)
      const { user, router } = renderStrict("/sessions")
      await openRow(user, read)
      expect(router.state.location.search).toMatchObject({ open: SESSION_ID })
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByRole("complementary", { name: sessionLabel(m, read.detail.summary.session) })).toBeNull())
      expect(router.state.location.search).not.toHaveProperty("open")
    })

    it("opening the URL with `open` docks that session's detail and keeps the key", async () => {
      const read = docked()
      host(read, [], undefined, shellReads)
      const { router } = renderStrict(`/sessions?open=${SESSION_ID}`)
      const panel = await screen.findByRole("complementary", { name: sessionLabel(m, read.detail.summary.session) })
      expect(await within(panel).findByText("Thin cloud after 02:00")).toBeInTheDocument()
      expect(router.state.location.search).toMatchObject({ open: SESSION_ID })
    })
  })

  it("shows the session's facts: values with their source, Unresolved where one is missing, a dash where one does not apply", async () => {
    const read = docked()
    host(read, [])
    const { user } = renderAt("/sessions")
    const panel = await openRow(user, read)
    const fact = (label: string) => within(panel).getByText(label, { selector: "dt" }).parentElement!
    await waitFor(() => expect(fact(m.session_camera())).toHaveTextContent("ASI2600MM"))
    expect(fact(m.session_camera())).toHaveTextContent(m.evidence_source_user())
    expect(fact(m.domain_criterion_binning())).toHaveTextContent("2×2")
    expect(fact(m.domain_criterion_binning())).toHaveTextContent(m.session_source_fits())
    expect(fact(m.session_column_exposure())).toHaveTextContent("300 s")
    expect(fact(m.run_col_integration())).toHaveTextContent("10m")
    expect(fact(m.sessions_column_frames())).toHaveTextContent("2")
    expect(fact(m.session_observing_night())).toHaveTextContent(formatNight("2026-09-12", true))
    expect(fact(m.session_field_gain())).toHaveTextContent(m.status_unresolved())
    expect(fact(m.sessions_column_target())).toHaveTextContent(m.status_unresolved())
    expect(fact(m.session_confirmed_by())).toHaveTextContent("–")
    expect(fact(m.session_confirmed_by())).not.toHaveTextContent(m.status_unresolved())
  })

  it("shows stored gain and binning as read: fractional gain exact, binning Unresolved when Y is missing", async () => {
    const read = docked()
    read.detail.assets = [
      { id: "a1", effective: meta({ gain: 1.5, binningX: 2, binningY: null }), observed: meta({ gain: 1.5, binningX: 2, binningY: null }) },
      { id: "a2", effective: meta({ gain: 2, binningX: 2, binningY: null }), observed: meta({ gain: 2, binningX: 2, binningY: null }) },
    ] as never
    host(read, [])
    const { user } = renderAt("/sessions")
    const panel = await openRow(user, read)
    const fact = (label: string) => within(panel).getByText(label, { selector: "dt" }).parentElement!
    await waitFor(() => expect(fact(m.session_field_gain())).toHaveTextContent("1.5, 2"))
    expect(fact(m.domain_criterion_binning())).toHaveTextContent(m.status_unresolved())
    expect(fact(m.domain_criterion_binning())).not.toHaveTextContent("2×2")
    expect(fact(m.domain_criterion_binning())).not.toHaveTextContent(m.session_source_fits())
  })

  it("Edit… saves the notes with Save, and the dock reads the saved notes back", async () => {
    const saved: unknown[] = []
    const read = docked()
    host(read, [], (args) => {
      saved.push(args)
      read.detail.summary.session.notes = args.notes as string
      return read.detail.summary.session
    })
    const { user } = renderAt("/sessions")
    const panel = await openRow(user, read)
    expect(await within(panel).findByText("Thin cloud after 02:00")).toBeInTheDocument()
    await user.click(within(panel).getByRole("button", { name: m.session_label() }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_edit()}`) }))
    const dialog = await screen.findByRole("dialog")
    const notes = within(dialog).getByRole("textbox", { name: m.newproject_notes() })
    await user.clear(notes)
    await user.type(notes, "Dew on the corrector")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(saved).toEqual([{ sessionId: SESSION_ID, expectedDecisionRevision: 7, name: null, notes: "Dew on the corrector" }]))
    expect(await within(screen.getByRole("complementary")).findByText("Dew on the corrector")).toBeInTheDocument()
    expect(screen.queryByRole("dialog")).toBeNull()
  })

  it("Correct metadata… keeps Preview available with a non-numeric value: it focuses the value and asks the library nothing (FR-046)", async () => {
    const commands: string[] = []
    const read = docked()
    host(read, commands)
    const { user } = renderAt("/sessions")
    const panel = await openRow(user, read)
    await user.click(within(panel).getByRole("button", { name: m.session_label() }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_correct_metadata()}`) }))
    const dialog = await screen.findByRole("dialog")
    within(dialog).getByRole("combobox", { name: m.session_correction_field() }).focus()
    await user.keyboard("{ArrowDown}")
    await user.click(await screen.findByRole("option", { name: m.run_field_exposure() }))
    const value = within(dialog).getByRole("textbox", { name: m.run_field_exposure() })
    await user.type(value, "abc")
    await user.click(within(dialog).getByRole("button", { name: m.fields_template_preview() }))
    expect(value).toHaveFocus()
    expect(value).toBeInvalid()
    expect(commands).not.toContain("library_preview_metadata")
  })

  it("Edit… keeps the dialog and the draft open when the library refuses notes past its limit", async () => {
    const read = docked()
    const refusal = { ...conflict, code: "invalid_input", retry: "retry", currentRevision: null, field: "notes" }
    host(read, [], () => {
      throw refusal
    })
    const { user } = renderAt("/sessions")
    const panel = await openRow(user, read)
    await user.click(within(panel).getByRole("button", { name: m.session_label() }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_edit()}`) }))
    const dialog = await screen.findByRole("dialog")
    const notes = within(dialog).getByRole("textbox", { name: m.newproject_notes() })
    await user.clear(notes)
    await user.type(notes, "Too long")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
    expect(notes).toHaveValue("Too long")
    expect(within(panel).getByText("Thin cloud after 02:00")).toBeInTheDocument()
  })
})

describe("Session intake", () => {
  /** The session with NGC 7000 confirmed and its footprint verdict as given. */
  const confirmedFootprint = (qualified: boolean, extra: object[] = []) => {
    const base = librarySession()
    const assessment = base.targetAssessments[0]!
    return {
      ...base,
      detail: { ...base.detail, associations: [{ kind: "target", state: "confirmed", subjectId: "t-ngc7000", provenance: { source: "user" } }] },
      targetAssessments: [{ ...assessment, state: "confirmed", evidence: [{ kind: "coordinates", ra_deg: 316.7, dec_deg: 44.3, qualified }, ...extra] }],
    }
  }

  it("warns in the Target box when the confirmed Target's footprint does not hold the pointing (LIB-AC-39)", async () => {
    mockHost((command) => {
      if (command === "library_session") return confirmedFootprint(false)
      if (command === "pix_session_intake") return admission({ targetConfirmed: true })
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    const box = (await screen.findByText(m.session_chosen_target())).closest("section")!
    expect(await within(box).findByText(m.session_pointing_mismatch())).toBeInTheDocument()
  })

  it("shows no pointing warning when the field of view is unknown, as the missing geometry proves no mismatch", async () => {
    mockHost((command) => {
      if (command === "library_session") return confirmedFootprint(false, [{ kind: "unknown", field: "field_of_view" }])
      if (command === "pix_session_intake") return admission({ targetConfirmed: true })
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    await screen.findByText(m.session_chosen_target())
    expect(screen.queryByText(m.session_pointing_mismatch())).toBeNull()
  })

  it("shows no pointing warning when the confirmed Target's footprint holds the pointing", async () => {
    mockHost((command) => {
      if (command === "library_session") return confirmedFootprint(true)
      if (command === "pix_session_intake") return admission({ targetConfirmed: true })
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    await screen.findByText(m.session_chosen_target())
    expect(screen.queryByText(m.session_pointing_mismatch())).toBeNull()
  })

  it("confirms the chosen Target at the session's revisions; a stale one is refused and the choice stays", async () => {
    const associated: unknown[] = []
    let sessionReads = 0
    mockHost((command, args) => {
      if (command === "library_session") {
        sessionReads += 1
        return librarySession()
      }
      if (command === "pix_session_intake") return admission()
      if (command === "library_associate_target") {
        associated.push(args)
        throw conflict
      }
      return null
    })
    const { user } = renderAt(`/sessions/${SESSION_ID}?step=target`)
    const button = await screen.findByRole("button", { name: m.session_confirm_target() })
    const before = sessionReads
    await user.click(button)
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(associated).toEqual([{ expected: [{ sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }], targetId: "t-ngc7000" }])
    // The refusal re-read the session; the user's choice is still the chosen Target.
    await waitFor(() => expect(sessionReads).toBeGreaterThan(before))
    const chosen = screen.getByText(m.session_chosen_target()).closest("section")!
    expect(within(chosen).getByText("NGC 7000")).toBeInTheDocument()
    expect(screen.queryByText(m.session_no_target_chosen())).toBeNull()
  })

  it.each([[false], [true]])("confirms the Target for the same object and night in one step (unticked: %s)", async (untick) => {
    const withObject = (id: string, key: string, object: string): LibrarySession_Serialize => {
      const base = librarySession()
      const session = { ...base.detail.summary.session, id, key }
      return { ...base, detail: { ...base.detail, summary: { ...base.detail.summary, session }, assets: [{ id: `a-${id}`, effective: { raw: {}, object } }] } } as unknown as LibrarySession_Serialize
    }
    const night = (filter: string) => `capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=${filter}|exposure_s=300`
    const SECOND = "22222222-2222-2222-2222-222222222222"
    const THIRD = "33333333-3333-3333-3333-333333333333"
    const OTHER_NIGHT = "44444444-4444-4444-4444-444444444444"
    const reads = new Map([
      [SESSION_ID, withObject(SESSION_ID, night("Ha"), "NGC 7000")],
      [SECOND, withObject(SECOND, night("OIII"), "ngc  7000")],
      [THIRD, withObject(THIRD, night("L"), "M 31")],
      [OTHER_NIGHT, withObject(OTHER_NIGHT, night("Ha").replace("09-12", "09-13"), "NGC 7000")],
    ])
    const associated: unknown[] = []
    mockHost((command, args) => {
      if (command === "library_session") return reads.get((args as { sessionId: string }).sessionId)
      if (command === "library_list_sessions") return [...reads.values()].map((r) => r.detail.summary)
      if (command === "pix_session_intake") return admission()
      if (command === "library_associate_target") {
        associated.push(args)
        return []
      }
      return null
    })
    const { user } = renderAt(`/sessions/${SESSION_ID}?step=target`)
    // Only the same-object, same-night session is offered; the other object and the other night are not.
    const second = await screen.findByRole("checkbox", { name: new RegExp("OIII") })
    expect(screen.getAllByRole("checkbox")).toHaveLength(1)
    expect(second).toBeChecked()
    if (untick) await user.click(second)
    await user.click(await screen.findByRole("button", { name: m.session_confirm_target() }))
    await waitFor(() => expect(associated).toHaveLength(1))
    const own = { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }
    const sibling = { sessionId: SECOND, groupingRevision: 4, decisionRevision: 7 }
    expect(associated).toEqual([{ expected: untick ? [own] : [own, sibling], targetId: "t-ngc7000" }])
  })

  it("words the Target's centre in the field apart from the pointing inside the Target (D-W124)", async () => {
    const read = librarySession()
    const [assessment] = read.targetAssessments
    const fieldOnly = { ...read, targetAssessments: [{ ...assessment, state: "needs_review", evidence: [{ kind: "coordinates", ra_deg: 314.7, dec_deg: 44.3, qualified: true }, { kind: "footprint", overlap: 0, qualified: false }] }] } as unknown as LibrarySession_Serialize
    mockHost((command) => {
      if (command === "library_session") return fieldOnly
      if (command === "pix_session_intake") return admission()
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    const evidence = `${m.session_evidence_centre_in_field()} · ${m.session_evidence_pointing_unqualified()}`
    expect(await screen.findByText(evidence)).toBeInTheDocument()
    expect(screen.queryByText(m.session_evidence_pointing(), { exact: false })).toBeNull()
  })

  it("words a part of a large object, and offers a custom Target when nothing is in the field", async () => {
    const read = librarySession()
    const [assessment] = read.targetAssessments
    const part = { ...read, targetAssessments: [{ ...assessment, state: "needs_review", evidence: [{ kind: "coverage", cover: 0.05, fill: 0.99, part: true }] }] } as unknown as LibrarySession_Serialize
    mockHost((command) => {
      if (command === "library_session") return part
      if (command === "pix_session_intake") return admission()
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    expect(await screen.findByText(m.session_evidence_coverage_part({ cover: "5%" }))).toBeInTheDocument()
    cleanup()
    const empty = { ...read, targetAssessments: [] } as unknown as LibrarySession_Serialize
    mockHost((command) => {
      if (command === "library_session") return empty
      if (command === "pix_session_intake") return admission()
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    expect(await screen.findByText(m.session_custom_target_none())).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.session_custom_target() })).toBeInTheDocument()
  })

  it("names the OBJECT in the empty Target table instead of saying No OBJECT when the frames have one", async () => {
    const read = librarySession()
    const named = { ...read, targetAssessments: [], detail: { ...read.detail, assets: [{ id: "a-1", effective: { raw: {}, object: "NGC 6334" } }] } } as unknown as LibrarySession_Serialize
    mockHost((command) => {
      if (command === "library_session") return named
      if (command === "pix_session_intake") return admission()
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    expect(await screen.findByText(m.session_object_is({ object: "NGC 6334" }))).toBeInTheDocument()
    expect(screen.queryByText(m.session_no_object())).toBeNull()
  })

  it("shows the recorded and the corrected Target in a Corrections table (LIB-FR-20)", async () => {
    mockIPC((command) => {
      if (command === "library_session") {
        const read = librarySession()
        read.detail.associations = [{ sessionId: SESSION_ID, kind: "target", subjectId: "t-ngc7000", state: "confirmed", recorded: { subjectId: null, state: "unresolved", evidence: [], provenance: { source: "user" } } } as never]
        return read
      }
      if (command === "pix_session_intake") return rigStep()
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    const section = (await screen.findByRole("heading", { name: "Corrections" })).closest("section")!
    expect(within(section).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Field", "Recorded", "Corrected"])
    expect(within(section).getByRole("rowheader")).toHaveTextContent("Target")
    expect(within(section).getAllByRole("cell").map((c) => c.textContent)).toEqual(["–", "NGC 7000"])
  })

  it("shows the Corrections table only when the confirmed Target differs from the recorded one", async () => {
    const associate = (recorded: { subjectId: string | null; state: string }) => {
      mockIPC((command) => {
        if (command === "library_session") {
          const read = librarySession()
          read.detail.associations = [{ sessionId: SESSION_ID, kind: "target", subjectId: "t-ngc7000", state: "confirmed", recorded: { ...recorded, evidence: [], provenance: { source: "user" } } } as never]
          return read
        }
        if (command === "pix_session_intake") return rigStep()
        return null
      })
    }
    associate({ subjectId: null, state: "unresolved" })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    const section = (await screen.findByRole("heading", { name: "Corrections" })).closest("section")!
    expect(within(section).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Field", "Recorded", "Corrected"])
    expect(within(section).getByRole("rowheader")).toHaveTextContent("Target")
    expect(within(section).getAllByRole("cell").map((c) => c.textContent)).toEqual(["–", "NGC 7000"])
    cleanup()

    associate({ subjectId: "t-ngc7000", state: "suggested" })
    renderAt(`/sessions/${SESSION_ID}?step=target`)
    await screen.findByText(m.session_chosen_target())
    expect(screen.queryByRole("heading", { name: "Corrections" })).toBeNull()
  })

  it("shows the rig correction as Equipment, recorded – and corrected by name", async () => {
    mockIPC((command) => {
      if (command === "library_session") {
        const read = librarySession()
        read.detail.associations = [{ sessionId: SESSION_ID, kind: "equipment", subjectId: "rig-redcat", state: "confirmed", recorded: { subjectId: "rig-redcat", state: "needs_review", evidence: [], provenance: { source: "user" } } } as never]
        return read
      }
      if (command === "pix_session_intake") return { ...rigStep(), intake: { ...rigStep().intake, rigId: "rig-redcat" } }
      if (command === "library_list_equipment") return SAVED_RIGS
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=rig`)
    const section = (await screen.findByRole("heading", { name: "Corrections" })).closest("section")!
    expect(within(section).getByRole("rowheader")).toHaveTextContent("Equipment")
    await waitFor(() => expect(within(section).getAllByRole("cell").map((c) => c.textContent)).toEqual(["–", "RedCat 51"]))
  })

  it("confirms a saved rig the headers don't name, at the session's revisions as read", async () => {
    const confirmed: unknown[] = []
    mockHost((command, args) => {
      if (command === "library_session") return rigSession()
      if (command === "pix_session_intake") return rigStep()
      if (command === "library_list_equipment") return SAVED_RIGS
      if (command === "library_confirm_equipment") {
        confirmed.push(args)
        return []
      }
      return null
    })
    const { user } = renderAt(`/sessions/${SESSION_ID}?step=rig`)
    await pickRig(user, "Esprit 100")
    await user.click(confirmRigButton())
    await waitFor(() => expect(confirmed).toHaveLength(1))
    expect(confirmed[0]).toEqual({ expected: [{ sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }], equipmentId: "rig-esprit" })
  })

  it("re-reads the session after a stale rig confirmation and confirms the same pick at the new revision", async () => {
    let decisionRevision = 7
    const confirmed: unknown[] = []
    mockHost((command, args) => {
      if (command === "library_session") return rigSession(decisionRevision)
      if (command === "pix_session_intake") return rigStep()
      if (command === "library_list_equipment") return SAVED_RIGS
      if (command === "library_confirm_equipment") {
        confirmed.push(args)
        if (confirmed.length === 1) {
          decisionRevision = 8
          throw conflict
        }
        return []
      }
      return null
    })
    const { user } = renderAt(`/sessions/${SESSION_ID}?step=rig`)
    await pickRig(user, "Esprit 100")
    await user.click(confirmRigButton())
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(screen.getByRole("combobox", { name: m.session_choose_a_rig() })).toHaveValue("Esprit 100")
    await user.click(confirmRigButton())
    await waitFor(() => expect(confirmed).toHaveLength(2))
    expect(confirmed[1]).toEqual({ expected: [{ sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 8 }], equipmentId: "rig-esprit" })
  })

  it("says no rig is saved, and confirms nothing", async () => {
    mockHost((command) => {
      if (command === "library_session") return rigSession()
      if (command === "pix_session_intake") return rigStep()
      if (command === "library_list_equipment") return []
      return null
    })
    renderAt(`/sessions/${SESSION_ID}?step=rig`)
    expect(await screen.findByText(m.rigs_none_saved())).toBeInTheDocument()
    expect(screen.queryByRole("combobox", { name: m.session_choose_a_rig() })).toBeNull()
    expect(screen.getByRole("button", { name: m.session_confirm_rig() })).toHaveAttribute("aria-disabled", "true")
  })

  it("words a failed rig read with Retry, and offers the saved rigs once a retry reads them", async () => {
    let reads = 0
    mockHost((command) => {
      if (command === "library_session") return rigSession()
      if (command === "pix_session_intake") return rigStep()
      if (command === "library_list_equipment") {
        reads += 1
        if (reads === 1) throw { ...conflict, code: "persistence_failure", retry: "retry", currentRevision: null }
        return SAVED_RIGS
      }
      return null
    })
    const { user } = renderAt(`/sessions/${SESSION_ID}?step=rig`)
    expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
    expect(screen.queryByRole("combobox", { name: m.session_choose_a_rig() })).toBeNull()
    await user.click(screen.getByRole("button", { name: m.verb_retry() }))
    await pickRig(user, "Esprit 100")
    expect(screen.queryByText("PlateVault couldn't read this from the library.")).toBeNull()
  })

  it("hosts the injected review body on Review and returns to Sessions once it reports Finish with nothing else queued", async () => {
    mockHost((command) => {
      if (command === "library_list_sessions") return []
      if (command === "library_session") return librarySession()
      if (command === "pix_session_intake") return admission({ targetConfirmed: true, rigId: "rig-1" })
      if (command === "rig_filters_get") return null
      return null
    })
    const { user, router } = renderAt(`/sessions/${SESSION_ID}?step=review`)
    await user.click(await screen.findByRole("button", { name: `stand-in review of ${SESSION_ID}` }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions"))
  })

  it("adds to a Project at the revisions read again after a conflict", async () => {
    let revision = 4
    const added: unknown[] = []
    mockHost((command, args) => {
      if (command === "project_list") return [{ id: "p1", name: "Cygnus HOO", lifecycle: "open", revision, subjects: [], rigCount: 1, goalCount: 0 }]
      if (command === "project_preview_session_addition")
        return { projectId: "p1", projectRevision: revision, session: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }, targetId: "t-ngc7000", addsSubject: true, addedRig: null, note: null }
      if (command === "project_add_session") {
        added.push(args)
        if (added.length === 1) {
          revision = 5
          throw conflict
        }
        return { project: {}, addition: {} }
      }
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <AddToProjectDialog session={{ sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }} target={{ id: "t-ngc7000", designation: "NGC 7000" }} sessionName="12 Sep · Ha" open onOpenChange={() => undefined} />
      </QueryClientProvider>,
    )
    const user = userEvent.setup()
    const add = () => screen.getByRole("button", { name: new RegExp(`^(${m.session_add_session()}|${m.verb_retry()})$`) })
    await waitFor(() => expect(add()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add())
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    await user.click(add())
    await waitFor(() => expect(added).toHaveLength(2))
    expect(added[1]).toEqual({ session: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }, projectId: "p1", expectedRevision: 5, targetId: "t-ngc7000", addsSubject: true })
  })

  /** The detail page rendered NGC 7000 at decision 7; the session has since moved to M 81 at decision 8. */
  const movedPreview = { projectId: "p1", projectRevision: 4, session: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 8 }, targetId: "t-m81", addsSubject: true, addedRig: null, note: null }
  const PROJECTS = [{ id: "p1", name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: [], rigCount: 1, goalCount: 0 }]

  async function openAddFromDetail() {
    const { user } = renderAt(`/sessions/${SESSION_ID}`)
    await user.click(await screen.findByRole("button", { name: m.session_label() }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_add_to_project()}`) }))
    return { user, dialog: await screen.findByRole("dialog", { name: m.session_add_to_project() }) }
  }

  it("review-8 probe: a Target change since the detail read blocks Add and sends no write", async () => {
    const added: unknown[] = []
    mockHost((command, args) => {
      // Every detail read still shows NGC 7000 at decision 7: the preview alone has moved.
      if (command === "library_session") return confirmedSession("t-ngc7000", "NGC 7000", 7)
      if (command === "pix_session_intake") return admission({ targetConfirmed: true })
      if (command === "project_list") return PROJECTS
      if (command === "project_preview_session_addition") return movedPreview
      if (command === "project_add_session") added.push(args)
      return null
    })
    const { user, dialog } = await openAddFromDetail()
    const add = () => within(dialog).getByRole("button", { name: m.session_add_session() })
    await waitFor(() => expect(add()).toHaveAccessibleDescription(expect.stringContaining(m.session_target_changed())))
    expect(within(dialog).getByText("NGC 7000")).toBeInTheDocument()
    expect(add()).toHaveAttribute("aria-disabled", "true")
    await user.click(add())
    expect(added).toEqual([])
  })

  it("review-8 probe: after the refresh the dialog names the new Target, and Add sends the rendered Target and revision", async () => {
    const added: unknown[] = []
    let reads = 0
    mockHost((command, args) => {
      if (command === "library_session") {
        reads += 1
        return reads === 1 ? confirmedSession("t-ngc7000", "NGC 7000", 7) : confirmedSession("t-m81", "M 81", 8)
      }
      if (command === "pix_session_intake") return admission({ targetConfirmed: true })
      if (command === "project_list") return PROJECTS
      if (command === "project_preview_session_addition") return movedPreview
      if (command === "project_add_session") {
        added.push(args)
        return { project: {}, addition: {} }
      }
      return null
    })
    const { user, dialog } = await openAddFromDetail()
    expect(await within(dialog).findByText("M 81")).toBeInTheDocument()
    const add = () => within(dialog).getByRole("button", { name: m.session_add_session() })
    await waitFor(() => expect(add()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add())
    await waitFor(() => expect(added).toHaveLength(1))
    expect(added[0]).toEqual({ session: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 8 }, projectId: "p1", expectedRevision: 4, targetId: "t-m81", addsSubject: true })
  })

  it("names the preview's Target where the caller showed none, and sends the caller's revision", async () => {
    const added: unknown[] = []
    mockHost((command, args) => {
      if (command === "library_session") return confirmedSession("t-m81", "M 81", 8)
      if (command === "project_list") return PROJECTS
      if (command === "project_preview_session_addition") return movedPreview
      if (command === "project_add_session") {
        added.push(args)
        return { project: {}, addition: {} }
      }
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <AddToProjectDialog session={{ sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 8 }} target={null} sessionName="12 Sep · Ha" open onOpenChange={() => undefined} />
      </QueryClientProvider>,
    )
    expect(await screen.findByText("M 81")).toBeInTheDocument()
    const add = () => screen.getByRole("button", { name: m.session_add_session() })
    await waitFor(() => expect(add()).not.toHaveAttribute("aria-disabled", "true"))
    await userEvent.setup().click(add())
    await waitFor(() => expect(added).toHaveLength(1))
    expect(added[0]).toMatchObject({ session: { decisionRevision: 8 }, targetId: "t-m81" })
  })
})


/** Tonight at Backyard under CRITERIA, with M 31's window. */
function tonight(): Tonight_Serialize {
  const window = {
    key: "t-m31/site-1/2026-10-29T19:00Z",
    startUtc: "2026-10-29T19:00:00Z",
    endUtc: "2026-10-29T23:00:00Z",
    startLocal: "2026-10-29T20:00:00+01:00",
    endLocal: "2026-10-30T00:00:00+01:00",
    timeZone: "Europe/Amsterdam",
    durationMinutes: 240,
    night: "2026-10-29",
    siteName: "Backyard",
    peakAltitudeDeg: 70,
  }
  return {
    site: { id: "site-1", name: "Backyard", revision: 1, latitudeDeg: 52.09, longitudeDeg: 5.12, elevationM: null, obstructionFloorDeg: 0, bortleClass: null, sqmOverride: null, effectiveSqm: 20, sqmSource: "assumed" as const },
    timeZone: "Europe/Amsterdam",
    night: "2026-10-29",
    criteria: EFFECTIVE,
    goals: [],
    nextGoodNight: { state: "no_gradable_goal" },
    windows: [{ targetId: "t-m31", designation: "M 31", favourite: true, projects: [], window }],
    moon: null,
    moonLimits: [],
    darkness: null,
    method: "skymath",
    unavailableReason: null,
  }
}

function dashboard(tonight: Tonight_Serialize): HomeDashboard_Serialize {
  return {
    topLine: { needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, duplicates: 0 },
    projects: [],
    calibrationProcesses: [],
    newSessions: { needsTarget: [], needsReview: [], notInProject: [], unreviewed: [], readyToAdd: [] },
    tonight,
    runningWork: [],
  }
}

/** The reads of a Home with no location, no capture and no issue. */
function emptyHome(command: string): unknown {
  if (command === "library_list_locations") return []
  if (command === "library_new_captures") return { locations: [] }
  if (command === "library_list_operations") return []
  if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
  if (command === "library_list_sessions") return []
  if (command === "import_list") return []
  return null
}

describe("Home", () => {
  it("keeps an offline Captures location as offline, never as everything imported", () => {
    const location = { id: "loc-1", name: "NAS captures", path: encode("/Volumes/NAS"), role: "captures", identity: FINGERPRINT.identity, decisionRevision: 1, availability: "offline", freeBytes: null, usedBytes: null, lowSpace: null, lastObservedAt: null, lifecycle: "active", volumeKind: "network" } as const
    expect(locationIngestion(location, undefined, 0)).toEqual({ kind: "location", location, state: { kind: "offline" } })
    expect(locationIngestion({ ...location, availability: "available" }, undefined, 0)).toMatchObject({ state: { kind: "never-scanned" } })
  })

  it("asks for Home's criteria when none are stored, reading the dashboard for tonight only", async () => {
    const asked: unknown[] = []
    const host = eventHost((command, args) => {
      if (command === "home_dashboard") {
        asked.push(args)
        return dashboard({ ...tonight(), night: null, criteria: EFFECTIVE, windows: [], nextGoodNight: null, unavailableReason: "criteria_unreadable" })
      }
      if (command === "planning_library_criteria") return { criteria: VALUES, revision: 1 }
      return emptyHome(command)
    })
    const { user } = renderAt("/")
    // Tonight and the calendar both name the gap; only Tonight offers to set the criteria, and the calendar is not read.
    expect(await screen.findAllByText(m.home_criteria_unreadable())).toHaveLength(2)
    expect(host.calls).not.toContain("planning_calendar")
    expect(asked).toEqual([{ tonight: {} }])
    expect(host.calls).toContain("planning_library_criteria")
    await user.click(await screen.findByRole("button", { name: m.home_set_criteria() }))
    const dialog = await screen.findByRole("dialog", { name: m.home_criteria_title() })
    const altitude = within(dialog).getByLabelText(m.fields_label_unit({ label: m.criteria_min_altitude(), unit: m.criteria_unit_degrees() }))
    await user.type(altitude, "95")
    expect(await within(dialog).findByText(m.criteria_error_altitude())).toBeInTheDocument()
    expect(host.calls).not.toContain("planning_save_library_criteria")
  })

  it("repairs an undecodable stored row from the unreadable reason: seed draft, saved over the placeholder's revision, with no readable criteria", async () => {
    const saved: { criteria: unknown; expectedRevision: unknown }[] = []
    eventHost((command, args) => {
      if (command === "home_dashboard") return dashboard({ ...tonight(), night: null, criteria: { ...EFFECTIVE, libraryRevision: 9 }, windows: [], nextGoodNight: null, unavailableReason: "criteria_unreadable" })
      if (command === "planning_library_criteria") throw PERSISTENCE
      if (command === "planning_save_library_criteria") {
        saved.push({ criteria: args.criteria, expectedRevision: args.expectedRevision })
        return { criteria: args.criteria, revision: 10 }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/")
    await user.click(await screen.findByRole("button", { name: m.home_set_criteria() }))
    const dialog = await screen.findByRole("dialog", { name: m.home_criteria_title() })
    expect(within(dialog).getByLabelText(m.fields_label_unit({ label: m.criteria_min_altitude(), unit: m.criteria_unit_degrees() }))).toHaveValue(30)
    await user.click(within(dialog).getByRole("button", { name: m.home_save_criteria() }))
    await waitFor(() => expect(saved).toHaveLength(1))
    expect(saved[0]).toEqual({ criteria: SEED_CRITERIA, expectedRevision: 9 })
  })

  it("draws Open work as stages: pips, a goals bar in the goal's unit, waits and the next step as a button", async () => {
    const goal = { goal: { id: "g1", subjectId: "s1", kind: "frame_count", channel: "Ha", goalFrames: 120 }, inProject: { frames: 80, seconds: null, unknownExposureFrames: 0, unknownImageTypeFrames: 0 }, captured: { frames: 95, seconds: null, unknownExposureFrames: 0, unknownImageTypeFrames: 0 }, met: false, qualityBars: [], unknownForBar: 0 }
    const row = (id: string, name: string, goals: unknown[], next: unknown) => ({ project: { id, name, lifecycle: "open", revision: 1, subjects: ["NGC 7000"], rigCount: 2 }, goals, pendingChanges: 0, next })
    eventHost((command) => {
      if (command === "home_dashboard") return { ...dashboard(tonight()), projects: [row("p-1", "Cygnus", [goal], { kind: "waits_on_user", step: "sessions", waits: [{ kind: "suggestion_needs_calibration", sessionId: "s1" }] }), row("p-2", "Veil", [], { kind: "add_sessions" })] }
      if (command === "planning_library_criteria") return { criteria: VALUES, revision: 1 }
      return emptyHome(command)
    })
    renderAt("/")
    const cygnus = (await screen.findByText("Cygnus")).closest("tr") as HTMLElement
    const veil = screen.getByText("Veil").closest("tr") as HTMLElement
    for (const header of [m.home_column_project(), m.home_column_stage(), m.home_column_goals(), m.home_column_waits(), m.home_column_next()]) expect(screen.getAllByRole("columnheader", { name: new RegExp(header) }).length).toBeGreaterThan(0)
    expect(within(cygnus).getByText(/NGC 7000 · 2 rigs/)).toBeInTheDocument()
    // Stage: five pips in both rows, the current one marked, the name as text.
    expect(cygnus.querySelectorAll("[data-pip]")).toHaveLength(5)
    expect(cygnus.querySelector("[data-pip=calibrate]")).toHaveAttribute("data-state", "current")
    expect(within(cygnus).getByText(m.home_stage_calibrate())).toBeInTheDocument()
    expect(veil.querySelector("[data-pip=goals]")).toHaveAttribute("data-state", "current")
    // Goals read in frames, not hours; the two parts are named in text.
    expect(within(cygnus).getByText(/80 \/ 120 frames · \+15 frames waiting/)).toBeInTheDocument()
    expect(cygnus.querySelector("[data-segment=in-project]")).toHaveStyle({ width: "66.66666666666666%" })
    expect(cygnus.querySelector("[data-segment=waiting]")).toBeInTheDocument()
    expect(cygnus.querySelector("[data-segment=waiting]")?.className).toContain("border-foreground")
    expect(within(cygnus).queryByText(/Flats/)).toBeNull()
    expect(within(veil).getByText(m.home_goals_none())).toBeInTheDocument()
    expect(within(cygnus).getByText(m.home_wait_calibration())).toBeInTheDocument()
    expect(within(veil).getByRole("button", { name: m.project_add_sessions() })).toBeInTheDocument()
  })

  it("saves the criteria at the revision read; a conflict reads them again and the next save names the new revision", async () => {
    let revision = 2
    const saved: { criteria: unknown; expectedRevision: unknown }[] = []
    const host = eventHost((command, args) => {
      if (command === "home_dashboard") return dashboard(tonight())
      if (command === "planning_library_criteria") return { criteria: VALUES, revision }
      if (command === "planning_save_library_criteria") {
        saved.push({ criteria: args.criteria, expectedRevision: args.expectedRevision })
        if (saved.length === 1) {
          revision = 3
          throw { ...conflict, currentRevision: 3 }
        }
        return { criteria: args.criteria, revision: 4 }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/")
    await user.click(await screen.findByRole("button", { name: m.home_edit_criteria() }))
    const dialog = await screen.findByRole("dialog", { name: m.home_criteria_title() })
    const altitude = within(dialog).getByLabelText(m.fields_label_unit({ label: m.criteria_min_altitude(), unit: m.criteria_unit_degrees() }))
    await user.clear(altitude)
    await user.type(altitude, "35")
    const save = within(dialog).getByRole("button", { name: m.home_save_criteria() })
    await user.click(save)
    await waitFor(() => expect(saved).toHaveLength(1))
    expect(saved[0]).toEqual({ criteria: { ...VALUES, minAltitudeDeg: 35 }, expectedRevision: 2 })
    // The conflict keeps the dialog and the user's value, and the criteria are read again.
    await waitFor(() => expect(host.calls.filter((c) => c === "planning_library_criteria").length).toBeGreaterThan(1))
    expect(altitude).toHaveValue(35)
    await user.click(save)
    await waitFor(() => expect(saved).toHaveLength(2))
    expect(saved[1]).toEqual({ criteria: { ...VALUES, minAltitudeDeg: 35 }, expectedRevision: 3 })
  })

  it("shows a library refusal that names a field on that field, until the user changes it", async () => {
    let saves = 0
    eventHost((command) => {
      if (command === "home_dashboard") return dashboard(tonight())
      if (command === "planning_library_criteria") return { criteria: VALUES, revision: 2 }
      if (command === "planning_save_library_criteria") {
        saves += 1
        throw { ...conflict, code: "invalid_input", retry: "retry", currentRevision: null, field: "minDurationMinutes" }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/")
    await user.click(await screen.findByRole("button", { name: m.home_edit_criteria() }))
    const dialog = await screen.findByRole("dialog", { name: m.home_criteria_title() })
    const duration = within(dialog).getByLabelText(m.fields_label_unit({ label: m.criteria_min_duration(), unit: m.criteria_unit_minutes() }))
    const altitude = within(dialog).getByLabelText(m.fields_label_unit({ label: m.criteria_min_altitude(), unit: m.criteria_unit_degrees() }))
    await user.click(within(dialog).getByRole("button", { name: m.home_save_criteria() }))
    await waitFor(() => expect(saves).toBe(1))
    expect(await within(dialog).findByText(m.form_field_refused())).toBeInTheDocument()
    expect(duration).toHaveAttribute("aria-invalid", "true")
    expect(duration).toHaveAccessibleDescription(expect.stringContaining(m.form_field_refused()))
    expect(altitude).not.toHaveAttribute("aria-invalid", "true")
    await user.type(duration, "5")
    expect(within(dialog).queryByText(m.form_field_refused())).toBeNull()
  })

  it("names the OBJECT header on each Needs a Target row, or No OBJECT when no frame has one (PRJ-FR-19)", async () => {
    const read = (id: string, object: string | null) => {
      const base = librarySession()
      const summary = { ...base.detail.summary, session: { ...base.detail.summary.session, id } }
      const asset = { id: `a-${id}`, effective: { raw: {}, object } }
      return { sessionId: id, read: { ...base, detail: { ...base.detail, summary, assets: [asset] } } }
    }
    const withObject = read("22222222-2222-2222-2222-222222222222", "Cygnus field")
    const without = read("33333333-3333-3333-3333-333333333333", null)
    const row = (r: typeof withObject) => ({ session: r.read.detail.summary, actions: [{ kind: "choose_target" }] })
    eventHost((command, args) => {
      if (command === "home_dashboard") {
        const base = dashboard(tonight())
        return { ...base, topLine: { ...base.topLine, needsTarget: 2 }, newSessions: { ...base.newSessions, needsTarget: [row(withObject), row(without)] } }
      }
      if (command === "planning_library_criteria") return { criteria: VALUES, revision: 1 }
      if (command === "library_session") {
        const asked = JSON.stringify(args)
        return [withObject, without].find((r) => asked.includes(r.sessionId))?.read
      }
      return emptyHome(command)
    })
    renderAt("/")
    expect(await screen.findByText(m.home_needs_object({ group: m.sessions_filter_needs_target(), object: m.session_object_is({ object: "Cygnus field" }) }))).toBeInTheDocument()
    expect(await screen.findByText(m.home_needs_object({ group: m.sessions_filter_needs_target(), object: m.session_no_object() }))).toBeInTheDocument()
  })

  it("renders the dashboard's sections once the criteria are set", async () => {
    eventHost((command) => {
      if (command === "home_dashboard") return dashboard(tonight())
      if (command === "planning_library_criteria") return { criteria: VALUES, revision: 1 }
      return emptyHome(command)
    })
    renderAt("/")
    expect(await screen.findByText(m.home_no_unfinished_goals())).toBeInTheDocument()
    expect(screen.getByText(m.home_tonight_at({ site: "Backyard" }))).toBeInTheDocument()
    expect(screen.queryByText(m.home_criteria_unreadable())).toBeNull()
    expect(screen.queryByText(/available yet/i)).toBeNull()
    expect(screen.getByRole("button", { name: m.home_edit_criteria() })).toBeInTheDocument()
  })

  const homeLocation = (id: string, name: string, over: object = {}) => ({ location: { id, name, path: encode(`/Astro/${name}`), role: "captures", identity: FINGERPRINT.identity, decisionRevision: 1, availability: "available", freeBytes: null, usedBytes: null, lowSpace: null, lastObservedAt: null, lifecycle: "active", volumeKind: "local", ...over }, failure: null })
  const completedScan = { id: "scan-1", locationId: "loc-1", state: "completed", progress: {}, issues: [], completeScopes: [], incompleteScopes: [], startedAt: "2026-10-29T10:00:00Z", finishedAt: "2026-10-29T10:01:00Z" }
  const counts = (over: object) => ({ ready: 0, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0, ...over })
  const importEntry = (id: string, state: string, summary: object) => ({ id, sourcePath: encode(`/Volumes/${id}`), state, summary: counts(summary), updatedAt: "2026-10-31T10:00:00Z" })

  it("says everything is imported once the locations and the import list answer with nothing waiting", async () => {
    const asked: unknown[] = []
    mockHost((command, args) => {
      if (command === "import_list") {
        asked.push(args)
        return []
      }
      if (command === "library_list_locations") return [homeLocation("loc-1", "Captures")]
      if (command === "library_new_captures") return { locations: [{ locationId: "loc-1", newFiles: 0, live: true }] }
      if (command === "library_list_operations") return [completedScan]
      return null
    })
    renderAt("/")
    expect(await screen.findByText(m.home_everything_imported())).toBeInTheDocument()
    expect(asked).toContainEqual({ states: ["running", "interrupted", "failed", "partial"] })
  })

  // A full scan a restart stopped: its interrupted scope is the location root, and it
  // also left a failed subtree. Retry rescans the interrupted scope once, which
  // covers the subtree; the catalog refuses a second scan while the first runs.
  const root = encode("")
  const failedSubtree = encode("night2")
  const interruptedScan = { ...completedScan, state: "partial", interruptedScope: root, incompleteScopes: [failedSubtree, root] }
  const BUSY = { ...PERSISTENCE, code: "invalid_input", retry: "none" }
  function serveInterrupted(retry: (scope: unknown, running: boolean) => unknown) {
    const calls: { command: string; args: unknown }[] = []
    let running = false
    mockHost((command, args) => {
      calls.push({ command, args })
      if (command === "import_list") return []
      if (command === "library_list_locations") return [homeLocation("loc-1", "Captures")]
      if (command === "library_new_captures") return { locations: [{ locationId: "loc-1", newFiles: 0, live: true }] }
      if (command === "library_list_operations") return [running ? { ...interruptedScan, state: "running" } : interruptedScan]
      if (command === "library_retry_scope") {
        const reply = retry((args as { scope: unknown }).scope, running)
        running = true
        return reply
      }
      return null
    })
    return calls
  }

  it("reads an interrupted scan as Interrupted and Retry rescans its interrupted root once, not each scope (FR-039)", async () => {
    const calls = serveInterrupted((_scope, running) => {
      if (running) throw BUSY
      return { ...interruptedScan, state: "running" }
    })
    renderAt("/")
    const section = await screen.findByRole("table", { name: m.home_ingestions() })
    expect(await within(section).findByText(m.home_scan_interrupted())).toBeInTheDocument()
    expect(within(section).queryByText(m.home_scan_unfinished())).toBeNull()
    await userEvent.click(within(section).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(calls.filter((c) => c.command === "library_retry_scope").map((c) => c.args)).toEqual([{ locationId: "loc-1", scope: root }]))
    await waitFor(() => expect(within(section).queryByText(m.home_scan_interrupted())).toBeNull())
    expect(calls.filter((c) => c.command === "library_retry_scope")).toHaveLength(1)
    expect(screen.queryByText(m.action_failure_invalid_input())).toBeNull()
    expect(calls.some((c) => c.command === "library_start_scan")).toBe(false)
  })

  it("shows a refused Retry of the interrupted root instead of hiding it (FR-039)", async () => {
    serveInterrupted(() => {
      throw BUSY
    })
    renderAt("/")
    const section = await screen.findByRole("table", { name: m.home_ingestions() })
    await userEvent.click(await within(section).findByRole("button", { name: m.verb_retry() }))
    expect(await screen.findByText(m.action_failure_invalid_input())).toBeInTheDocument()
  })

  it("never says everything is imported while the import list can't be read", async () => {
    mockHost((command) => {
      if (command === "import_list") throw { ...conflict, code: "persistence_failure", retry: "retry", currentRevision: null }
      if (command === "library_list_locations") return [homeLocation("loc-1", "Captures")]
      if (command === "library_new_captures") return { locations: [{ locationId: "loc-1", newFiles: 0, live: true }] }
      if (command === "library_list_operations") return [completedScan]
      return null
    })
    renderAt("/")
    const section = await screen.findByRole("table", { name: m.home_ingestions() })
    expect(await within(section).findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(screen.queryByText(m.home_everything_imported())).toBeNull()
  })

  it("lists running, stopped, failed and partial imports from the import list, with Retry on the stopped one and Dismiss on the settled ones", async () => {
    mockHost((command) => {
      if (command === "import_list")
        return [
          importEntry("RUN", "running", { imported: 2, pending: 2 }),
          importEntry("STOP", "interrupted", { imported: 1, pending: 3 }),
          importEntry("FAIL", "failed", { failed: 2 }),
          importEntry("PART", "partial", { imported: 1, failed: 1 }),
        ]
      return emptyHome(command)
    })
    renderAt("/")
    expect(await screen.findByText(m.home_importing({ count: 4, files: "4", percent: 50 }))).toBeInTheDocument()
    expect(screen.getByText(m.home_import_stopped())).toBeInTheDocument()
    expect(screen.getByText(m.home_import_failed())).toBeInTheDocument()
    expect(screen.getByText(m.home_import_partial())).toBeInTheDocument()
    expect(screen.getAllByRole("button", { name: m.verb_retry() })).toHaveLength(1)
    expect(screen.getAllByRole("button", { name: m.verb_dismiss() })).toHaveLength(2)
    expect(screen.queryByText(m.home_everything_imported())).toBeNull()
  })

  it("drops a failed import's row on Dismiss, which brings back the location rows it pushed out", async () => {
    let imports = ["F1", "F2", "F3", "F4", "P5"].map((id) => importEntry(id, id.startsWith("P") ? "partial" : "failed", id.startsWith("P") ? { imported: 1, failed: 1 } : { failed: 1 }))
    const dismissed: unknown[] = []
    mockHost((command, args) => {
      if (command === "import_list") return imports
      if (command === "import_dismiss") {
        const { id } = args as { id: string }
        dismissed.push(id)
        imports = imports.filter((entry) => entry.id !== id)
        return null
      }
      if (command === "library_list_locations") return [homeLocation("loc-1", "Captures")]
      if (command === "library_new_captures") return { locations: [{ locationId: "loc-1", newFiles: 0, live: true }] }
      return emptyHome(command)
    })
    const { user } = renderAt("/")
    const section = await screen.findByRole("table", { name: m.home_ingestions() })
    expect(await within(section).findAllByRole("button", { name: m.verb_dismiss() })).toHaveLength(5)
    expect(within(section).queryByText(m.home_never_scanned())).toBeNull()
    await user.click(within(section).getAllByRole("button", { name: m.verb_dismiss() })[0] as HTMLElement)
    expect(await within(section).findByText(m.home_never_scanned())).toBeInTheDocument()
    expect(dismissed).toEqual(["F1"])
    expect(within(section).getAllByRole("button", { name: m.verb_dismiss() })).toHaveLength(4)
  })

  it("abandons an interrupted import from its row menu after a confirm, and offers no Abandon on a failed one", async () => {
    let imports = [importEntry("STOP", "interrupted", { imported: 1, pending: 3 }), importEntry("FAIL", "failed", { failed: 2 })]
    const abandoned: unknown[] = []
    mockHost((command, args) => {
      if (command === "import_list") return imports
      if (command === "import_abandon") {
        abandoned.push((args as { id: string }).id)
        imports = imports.map((entry) => (entry.id === "STOP" ? { ...entry, state: "failed" } : entry))
        return null
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/")
    const section = await screen.findByRole("table", { name: m.home_ingestions() })
    const row = (await within(section).findByText("/Volumes/STOP")).closest("tr") as HTMLElement
    await user.click(within(row).getAllByRole("button").at(-1) as HTMLElement)
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.verb_abandon()}`) }))
    const dialog = await screen.findByRole("alertdialog", { name: m.import_abandon_title() })
    expect(abandoned).toEqual([])
    await user.click(within(dialog).getByRole("button", { name: m.verb_abandon() }))
    await waitFor(() => expect(abandoned).toEqual(["STOP"]))
    await waitFor(() => expect(within(section).queryByRole("button", { name: m.verb_retry() })).toBeNull())
  })

  it("shows each location's free space with the low-space flag, and unknown, never zero, while offline", async () => {
    mockHost((command) => {
      if (command === "library_list_locations")
        return [
          homeLocation("loc-1", "Archive", { freeBytes: 40_000_000_000, lowSpace: true }),
          homeLocation("loc-2", "Captures", { freeBytes: 900_000_000_000, lowSpace: false }),
          homeLocation("loc-3", "NAS", { availability: "offline" }),
        ]
      return emptyHome(command)
    })
    renderAt("/")
    const status = await screen.findByRole("table", { name: m.home_locations() })
    expect(await within(status).findByText(m.import_free({ size: formatBytes(40_000_000_000) }))).toBeInTheDocument()
    expect(within(status).getByText(m.import_free({ size: formatBytes(900_000_000_000) }))).toBeInTheDocument()
    expect(within(status).getAllByText(m.status_low_space())).toHaveLength(1)
    expect(within(status).getByText(m.status_unknown())).toBeInTheDocument()
  })
})

describe("Sessions › Clean up library (STO-FR-18)", () => {
  it("opens the library clean-up review from the Sessions page and reads it only then", async () => {
    const summary = librarySession().detail.summary
    const reads: string[] = []
    eventHost((command) => {
      if (command === "library_list_sessions") return [summary]
      if (command === "library_cleanup_review") {
        reads.push(command)
        return { digest: "dg", groups: [] }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/sessions")
    await screen.findAllByRole("rowheader")
    expect(reads).toEqual([])
    await user.click(screen.getByRole("button", { name: "Clean up library…" }))
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    expect(await within(dialog).findByRole("table", { name: "Move duplicate copies to Trash: none left" })).toBeInTheDocument()
    expect(reads).toEqual(["library_cleanup_review"])
  })

  it("shows the clean-up result over an archive warning left open, and the warning again once the result closes", async () => {
    const summary = librarySession().detail.summary
    const file = archiveFile("a1", "a.fits")
    const moved = encode("/Spare/C-1.fit")
    eventHost((command) => {
      if (command === "library_list_sessions") return [summary]
      if (command === "archive_destinations") return ARCHIVE_DESTINATIONS
      if (command === "sessions_archive_review") return { projectId: null, destination: "loc-1", sessions: [{ sessionId: SESSION_ID, files: [file], keptBy: [], hold: null }], links: [], digest: "d1" }
      if (command === "sessions_archive")
        return { storageOperationId: "op-1", projectId: null, settled: true, moves: [{ seq: 1, sessionId: SESSION_ID, file, repointed: false, outcome: "blocked", reason: { code: "destination_occupied", detail: "x" } }], repointedLinks: [] }
      if (command === "library_cleanup_review")
        return { digest: "dg", groups: [{ group: "duplicate_copies", items: [{ id: "asset-c1", files: [moved], sizeBytes: 1000, kept: encode("/Cold/C-1.fit") }], sizeBytes: 1000, refused: [], preselected: false }] }
      if (command === "library_cleanup") return { moved: [moved], refused: [], partial: [], uncertain: [], unrecorded: [], failed: [] }
      return emptyHome(command)
    })
    const { user, dialog } = await openArchive()
    const archive = within(dialog).getByRole("button", { name: m.wrapup_archive_title() })
    await waitFor(() => expect(archive).toBeEnabled())
    await user.click(archive)
    expect(await screen.findByText(m.sessions_archive_some_stayed({ count: 1 }))).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: "Clean up library…" }))
    const cleanup = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(cleanup).findByText("/Spare/C-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(cleanup).getByRole("button", { name: "Move to Trash" }))
    const result = await screen.findByRole("table", { name: "Moved 1 files to the Trash · 0 stayed" })
    expect(within(result).getByText("/Spare/C-1.fit")).toBeInTheDocument()
    expect(screen.queryByText(m.sessions_archive_some_stayed({ count: 1 }))).not.toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.verb_close() }))
    expect(await screen.findByText(m.sessions_archive_some_stayed({ count: 1 }))).toBeInTheDocument()
  })
})

const archivePlace = (id: string, name: string) => ({
  id,
  name,
  path: encode(`/Astro/${name}`),
  role: "captures",
  identity: { volume: { filesystem: "apfs", stableId: `vol-${name}`, fileIdsStable: true, case: "insensitive", normalization: "insensitive" }, fileId: null },
  decisionRevision: 1,
  availability: "available",
  freeBytes: 5000,
  usedBytes: 1000,
  lowSpace: false,
  lastObservedAt: null,
  lifecycle: "active",
  volumeKind: "local",
})
const ARCHIVE_DESTINATIONS = [{ location: archivePlace("loc-1", "Lights"), isDefault: true }, { location: archivePlace("loc-2", "Cold"), isDefault: false }]
const archiveFile = (assetId: string, name: string, to = "/Archive") => ({ assetId, from: encode(`/Astro/Lights/${name}`), to: encode(`${to}/${name}`), sizeBytes: 100 })

/** Opens Sessions › Archive… from the first row's menu. */
async function openArchive() {
  const { user } = renderAt("/sessions")
  const row = (await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement
  await user.click(within(row).getAllByRole("button").at(-1) as HTMLElement)
  await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.wrapup_archive_title()}`) }))
  return { user, dialog: await screen.findByRole("dialog") }
}

describe("Sessions › issues (063 FR-032, J38 S5a)", () => {
  // The library's real shape: a count owned by the library, not by any session.
  const count = (id: string, kind: string) => ({ id, kind, severity: "warning", count: 2, bytes: null, name: null, owner: { kind: "library" }, page: { kind: "sessions" }, dismissable: true, fingerprint: `fp-${id}` })
  const setup = (kind: string, filter: string) => {
    const summary = librarySession().detail.summary
    const other = { ...summary, session: { ...summary.session, id: "other-session", key: "other-key" } }
    const dismissed: unknown[] = []
    const restored: unknown[] = []
    let live = [count("i1", kind)]
    let gone: ReturnType<typeof count>[] = []
    eventHost((command, args) => {
      if (command === "library_list_sessions") return (args as { filter: string | null }).filter === filter ? [summary] : (args as { filter: string | null }).filter === null ? [summary, other] : []
      if (command === "library_session") return librarySession()
      if (command === "pix_session_intake") return admission()
      if (command === "library_issues") return { issues: live, dismissed: gone, counts: { danger: 0, warning: live.length, info: 0 }, pages: [] }
      if (command === "library_dismiss_issue") {
        dismissed.push(args)
        gone = live
        live = []
        return null
      }
      if (command === "library_restore_issue") {
        restored.push(args)
        live = gone
        gone = []
        return null
      }
      return emptyHome(command)
    })
    return { dismissed, restored }
  }
  const menuOf = async (user: ReturnType<typeof renderAt>["user"]) => user.click(within((await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement).getAllByRole("button").at(-1) as HTMLElement)

  it.each([
    ["needs-target", "needs_target", m.issue_needs_target({ count: 1 }), m.verb_assign()],
    ["not-in-project", "not_in_any_project", m.issue_not_in_project({ count: 1 }), m.verb_add()],
    ["needs-calibration", "needs_calibration", m.issue_needs_calibration({ count: 1 }), m.verb_review()],
  ])("shows a library-wide %s count on a member row as text and an action button", async (kind, filter, text, action) => {
    setup(kind, filter)
    renderAt("/sessions")
    const row = (await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement
    expect(await within(row).findByText(text)).toBeInTheDocument()
    expect(within(row).getByRole("button", { name: new RegExp(`^${action}`) })).toBeInTheDocument()
  })

  it("leaves a row that is not a member without the issue", async () => {
    setup("needs-calibration", "needs_calibration")
    renderAt("/sessions")
    const rows = await screen.findAllByRole("rowheader")
    await within(rows[0]?.closest("tr") as HTMLElement).findByText(m.issue_needs_calibration({ count: 1 }))
    expect(within(rows[1]?.closest("tr") as HTMLElement).queryByText(m.issue_needs_calibration({ count: 1 }))).toBeNull()
  })

  it("Pending work keeps the issue of a member on the second page of the library's read", async () => {
    const summary = librarySession().detail.summary
    const at = (id: string) => ({ ...summary, session: { ...summary.session, id, key: id } })
    const fillers = Array.from({ length: SESSION_PAGE }, (_, i) => at(`filler-${i}`))
    const late = at("page-two")
    const all = [...fillers, late]
    eventHost((command, args) => {
      const { filter, offset } = args as { filter: string | null; offset: number }
      if (command === "library_list_sessions") return (filter === null || filter === "needs_calibration" ? all : []).slice(offset, offset + SESSION_PAGE)
      if (command === "home_dashboard") return { ...dashboard(tonight()), topLine: { needsTarget: 0, notInAnyProject: 0, needsCalibration: all.length } }
      if (command === "library_issues") return { issues: [count("i1", "needs-calibration")], dismissed: [], counts: { danger: 0, warning: 1, info: 0 }, pages: [] }
      return emptyHome(command)
    })
    renderAt("/sessions?pending=1&q=page-two")
    const row = (await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement
    expect(await within(row).findByText(m.issue_needs_calibration({ count: 1 }))).toBeInTheDocument()
    expect(within(row).getByRole("button", { name: new RegExp(`^${m.verb_review()}`) })).toBeInTheDocument()
  })

  it("Assign opens the session's Target step", async () => {
    setup("needs-target", "needs_target")
    const { user } = renderAt("/sessions")
    const row = (await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement
    await user.click(await within(row).findByRole("button", { name: new RegExp(`^${m.verb_assign()}`) }))
    expect(await screen.findByRole("combobox", { name: m.session_choose_a_target() })).toBeInTheDocument()
  })

  it("Dismisses with the library's fingerprint, then Restores it from the row's menu", async () => {
    const { dismissed, restored } = setup("needs-calibration", "needs_calibration")
    const { user } = renderAt("/sessions")
    await screen.findAllByRole("rowheader")
    await menuOf(user)
    await user.click(await screen.findByRole("menuitem", { name: /^Dismiss issue/ }))
    await waitFor(() => expect(dismissed).toEqual([{ fingerprint: "fp-i1" }]))
    // The dismissed row stays where it is, and its menu offers Restore.
    await waitFor(() => expect(screen.getAllByRole("rowheader")).toHaveLength(2))
    await menuOf(user)
    await user.click(await screen.findByRole("menuitem", { name: /^Restore issue/ }))
    await waitFor(() => expect(restored).toEqual([{ fingerprint: "fp-i1" }]))
    const row = (await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement
    expect(await within(row).findByText(m.issue_needs_calibration({ count: 1 }))).toBeInTheDocument()
  })
})

describe("Sessions › Archive… (STO-FR-06, STO-FR-13, LIB-FR-17)", () => {
  it("reviews the session for the preselected Default, then archives at the review's digest to the destination picked", async () => {
    const summary = librarySession().detail.summary
    const place = archivePlace
    const file = { assetId: "a1", from: encode("/Astro/Lights/a.fits"), to: encode("/Archive/a.fits"), sizeBytes: 100 }
    const reviews: unknown[] = []
    const archived: unknown[] = []
    eventHost((command, args) => {
      if (command === "library_list_sessions") return [summary]
      if (command === "archive_destinations") return [{ location: place("loc-1", "Lights"), isDefault: true }, { location: place("loc-2", "Cold"), isDefault: false }]
      if (command === "sessions_archive_review") {
        reviews.push(args)
        const destination = (args as { destination: string }).destination
        return { projectId: null, destination, sessions: [{ sessionId: SESSION_ID, files: [file], keptBy: [], hold: null }], links: [], digest: `digest-${destination}` }
      }
      if (command === "sessions_archive") {
        archived.push(args)
        return { storageOperationId: "op-1", projectId: null, settled: true, moves: [], repointedLinks: [] }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/sessions")
    const row = (await screen.findAllByRole("rowheader"))[0]?.closest("tr") as HTMLElement
    await user.click(within(row).getAllByRole("button").at(-1) as HTMLElement)
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.wrapup_archive_title()}`) }))
    const dialog = await screen.findByRole("dialog")
    // The Default is reviewed first, named in the picker.
    await waitFor(() => expect(reviews).toEqual([{ sessions: [SESSION_ID], destination: "loc-1" }]))
    const picker = within(dialog).getByRole("combobox", { name: m.wrapup_destination() })
    expect(picker).toHaveTextContent(m.wrapup_destination_default({ name: "Lights" }))
    await user.click(picker)
    await user.click(await screen.findByRole("option", { name: "Cold" }))
    await waitFor(() => expect(reviews.at(-1)).toEqual({ sessions: [SESSION_ID], destination: "loc-2" }))
    await user.click(await within(dialog).findByRole("button", { name: m.wrapup_archive_title() }))
    await waitFor(() => expect(archived).toEqual([{ selection: { destination: "loc-2", sessions: [SESSION_ID], digest: "digest-loc-2" } }]))
  })

  it("lays out each file's from and to path, the View links it repoints with their Project, and the destination's checks before Archive; Cancel writes nothing", async () => {
    const summary = librarySession().detail.summary
    const file = archiveFile("a1", "a.fits")
    const archived: unknown[] = []
    eventHost((command) => {
      if (command === "library_list_sessions") return [summary]
      if (command === "archive_destinations") return ARCHIVE_DESTINATIONS
      if (command === "sessions_archive_review")
        return { projectId: null, destination: "loc-1", sessions: [{ sessionId: SESSION_ID, files: [file], keptBy: [], hold: null }], links: [{ projectId: "p-d", project: "Project D", generation: 1, seq: 1, assetId: "a1", link: encode("/Views/D/a.fits") }], digest: "d1" }
      if (command === "sessions_archive") archived.push(command)
      return emptyHome(command)
    })
    const { user, dialog } = await openArchive()
    // Source and proposed destination of each file, the repointed link and its Project.
    expect((await within(dialog).findAllByText("/Astro/Lights/a.fits")).length).toBeGreaterThan(0)
    expect(within(dialog).getAllByText("/Archive/a.fits").length).toBeGreaterThan(0)
    expect(within(dialog).getByText("/Views/D/a.fits")).toBeInTheDocument()
    expect(within(dialog).getByText("Project D")).toBeInTheDocument()
    // The destination's checks: its path, connection and volume.
    expect(within(dialog).getByText("/Astro/Lights")).toBeInTheDocument()
    expect(within(dialog).getByText(m.status_online())).toBeInTheDocument()
    expect(within(dialog).getByText("apfs · vol-Lights")).toBeInTheDocument()
    await waitFor(() => expect(within(dialog).getByRole("button", { name: m.wrapup_archive_title() })).toBeEnabled())
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    expect(archived).toEqual([])
  })

  it("an ok reply with a blocked move names the file that stayed and why, never closing as if every file moved", async () => {
    const summary = librarySession().detail.summary
    const file = archiveFile("a1", "a.fits")
    eventHost((command) => {
      if (command === "library_list_sessions") return [summary]
      if (command === "archive_destinations") return ARCHIVE_DESTINATIONS
      if (command === "sessions_archive_review") return { projectId: null, destination: "loc-1", sessions: [{ sessionId: SESSION_ID, files: [file], keptBy: [], hold: null }], links: [], digest: "d1" }
      if (command === "sessions_archive")
        return { storageOperationId: "op-1", projectId: null, settled: true, moves: [{ seq: 1, sessionId: SESSION_ID, file, repointed: false, outcome: "blocked", reason: { code: "destination_occupied", detail: "x" } }], repointedLinks: [] }
      return emptyHome(command)
    })
    const { user, dialog } = await openArchive()
    const archive = within(dialog).getByRole("button", { name: m.wrapup_archive_title() })
    await waitFor(() => expect(archive).toBeEnabled())
    await user.click(archive)
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    const report = (await screen.findByText(m.sessions_archive_some_stayed({ count: 1 }))).closest("[role=status]") as HTMLElement
    expect(within(report).getByText("/Astro/Lights/a.fits")).toBeInTheDocument()
    expect(within(report).getByText(m.import_reason_destination_occupied())).toBeInTheDocument()
  })

  it("a refused digest re-reads the review and waits for the user to confirm the new plan at its new digest", async () => {
    const summary = librarySession().detail.summary
    let reads = 0
    const archived: { selection: { digest: string } }[] = []
    eventHost((command, args) => {
      if (command === "library_list_sessions") return [summary]
      if (command === "archive_destinations") return ARCHIVE_DESTINATIONS
      if (command === "sessions_archive_review") {
        reads += 1
        const to = reads === 1 ? "/Archive" : "/Archive2"
        return { projectId: null, destination: "loc-1", sessions: [{ sessionId: SESSION_ID, files: [archiveFile("a1", "a.fits", to)], keptBy: [], hold: null }], links: [], digest: `d${reads}` }
      }
      if (command === "sessions_archive") {
        archived.push(args as { selection: { digest: string } })
        if (archived.length === 1) throw conflict
        return { storageOperationId: "op-1", projectId: null, settled: true, moves: [], repointedLinks: [] }
      }
      return emptyHome(command)
    })
    const { user, dialog } = await openArchive()
    const archive = () => within(dialog).getByRole("button", { name: new RegExp(`^(${m.wrapup_archive_title()}|${m.verb_retry()})$`) })
    await waitFor(() => expect(archive()).toBeEnabled())
    await user.click(archive())
    // Refused: the new plan is read and shown, and nothing is sent again without the user.
    expect(await within(dialog).findByText(m.sessions_archive_plan_changed())).toBeInTheDocument()
    expect(await within(dialog).findByText("/Archive2/a.fits")).toBeInTheDocument()
    await waitFor(() => expect(archive()).toBeEnabled())
    expect(archived.map((a) => a.selection.digest)).toEqual(["d1"])
    await user.click(archive())
    await waitFor(() => expect(archived.map((a) => a.selection.digest)).toEqual(["d1", "d2"]))
  })

  it("STO-AC-29: archives two selected sessions in one approval, leaving the one an open Project holds, named", async () => {
    const base = librarySession().detail
    const ids = ["44444444-4444-4444-4444-444444444444", "55555555-5555-5555-5555-555555555555", "66666666-6666-6666-6666-666666666666"] as const
    const [S4, S5, S6] = ids
    const summaries = ids.map((id, i) => ({ ...base.summary, session: { ...base.summary.session, id, key: base.summary.session.key.replace("Ha", ["Ha", "OIII", "SII"][i] ?? "Ha") } }))
    const reviews: unknown[] = []
    const archived: unknown[] = []
    eventHost((command, args) => {
      if (command === "library_list_sessions") return summaries
      if (command === "library_session") {
        const summary = summaries.find((s) => s.session.id === (args as { sessionId: string }).sessionId)
        return summary ? { ...librarySession(), detail: { ...base, summary } } : null
      }
      if (command === "archive_destinations") return ARCHIVE_DESTINATIONS
      if (command === "sessions_archive_review") {
        const asked = (args as { sessions: string[] }).sessions
        reviews.push(asked)
        const offers = asked.map((id) => (id === S4 ? { sessionId: id, files: [archiveFile("a4", "s4.fits")], keptBy: ["B"], hold: null } : { sessionId: id, files: [archiveFile(id === S5 ? "a5" : "a6", `${id === S5 ? "s5" : "s6"}.fits`)], keptBy: [], hold: null }))
        return { projectId: null, destination: "loc-1", sessions: offers, links: [], digest: asked.join("+") }
      }
      if (command === "sessions_archive") {
        archived.push(args)
        return { storageOperationId: "op-1", projectId: null, settled: true, moves: [], repointedLinks: [] }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/sessions")
    const rows = (await screen.findAllByRole("rowheader")).map((cell) => cell.closest("tr") as HTMLElement)
    expect(rows).toHaveLength(3)
    for (const row of rows) await user.click(within(row).getByRole("checkbox"))
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.wrapup_archive_title()}`) }))
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.wrapup_stays_used_by({ names: "B" }))).toBeInTheDocument()
    await waitFor(() => expect(reviews).toContainEqual([S5, S6]))
    expect(within(dialog).queryByText("/Archive/s4.fits")).not.toBeInTheDocument()
    const archive = within(dialog).getByRole("button", { name: m.wrapup_archive_title() })
    await waitFor(() => expect(archive).toBeEnabled())
    await user.click(archive)
    await waitFor(() => expect(archived).toEqual([{ selection: { destination: "loc-1", sessions: [S5, S6], digest: `${S5}+${S6}` } }]))
  })

  it("a Project that takes a session between the two reads shows Plan changed; Refresh re-reads the selection and confirms the rest at its own digest", async () => {
    const base = librarySession().detail
    const ids = ["44444444-4444-4444-4444-444444444444", "55555555-5555-5555-5555-555555555555", "66666666-6666-6666-6666-666666666666"] as const
    const [S4, S5, S6] = ids
    const summaries = ids.map((id, i) => ({ ...base.summary, session: { ...base.summary.session, id, key: base.summary.session.key.replace("Ha", ["Ha", "OIII", "SII"][i] ?? "Ha") } }))
    const reviews: string[][] = []
    const archived: unknown[] = []
    // Project C takes S5 once the first read of the selection is done.
    let s5Taken = false
    eventHost((command, args) => {
      if (command === "library_list_sessions") return summaries
      if (command === "library_session") {
        const summary = summaries.find((s) => s.session.id === (args as { sessionId: string }).sessionId)
        return summary ? { ...librarySession(), detail: { ...base, summary } } : null
      }
      if (command === "archive_destinations") return ARCHIVE_DESTINATIONS
      if (command === "sessions_archive_review") {
        const asked = (args as { sessions: string[] }).sessions
        reviews.push(asked)
        const offer = (id: string) => {
          const n = id === S4 ? "4" : id === S5 ? "5" : "6"
          const keptBy = id === S4 ? ["B"] : id === S5 && s5Taken ? ["C"] : []
          return { sessionId: id, files: [archiveFile(`a${n}`, `s${n}.fits`)], keptBy, hold: null }
        }
        const reply = { projectId: null, destination: "loc-1", sessions: asked.map(offer), links: [], digest: asked.join("+") }
        s5Taken = true
        return reply
      }
      if (command === "sessions_archive") {
        archived.push(args)
        return { storageOperationId: "op-1", projectId: null, settled: true, moves: [], repointedLinks: [] }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/sessions")
    const rows = (await screen.findAllByRole("rowheader")).map((cell) => cell.closest("tr") as HTMLElement)
    for (const row of rows) await user.click(within(row).getByRole("checkbox"))
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.wrapup_archive_title()}`) }))
    const dialog = await screen.findByRole("dialog")
    const archive = () => within(dialog).getByRole("button", { name: m.wrapup_archive_title() })
    // Both reads completed and disagree: Plan changed, S5 named with its new holder, nothing movable, no write.
    expect(await within(dialog).findByText(m.sessions_archive_plan_drifted_title())).toBeInTheDocument()
    expect(reviews).toEqual([[S4, S5, S6], [S5, S6]])
    expect(within(dialog).getByText(m.wrapup_stays_used_by({ names: "C" }))).toBeInTheDocument()
    expect(within(dialog).queryByText("/Archive/s6.fits")).not.toBeInTheDocument()
    expect(archive()).toHaveAttribute("aria-disabled", "true")
    // Refresh reads the whole selection again, then S6 on its own, and lays out S6's paths.
    await user.click(within(dialog).getByRole("button", { name: m.sessions_archive_refresh() }))
    expect(await within(dialog).findByText("/Archive/s6.fits")).toBeInTheDocument()
    expect(reviews.filter((r) => r.length === 3)).toHaveLength(2)
    expect(reviews.at(-1)).toEqual([S6])
    expect(within(dialog).queryByText(m.sessions_archive_plan_drifted_title())).not.toBeInTheDocument()
    expect(within(dialog).getByText(m.wrapup_stays_used_by({ names: "B" }))).toBeInTheDocument()
    expect(within(dialog).getByText(m.wrapup_stays_used_by({ names: "C" }))).toBeInTheDocument()
    expect(within(dialog).queryByText("/Archive/s5.fits")).not.toBeInTheDocument()
    // Still open, still no write until the user confirms the new plan at S6's digest.
    expect(archived).toEqual([])
    await waitFor(() => expect(archive()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(archive())
    await waitFor(() => expect(archived).toEqual([{ selection: { destination: "loc-1", sessions: [S6], digest: S6 } }]))
  })
})

describe("Sessions grouping by night (J19 S8)", () => {
  const listed = (id: string, night: string, filter: string) => ({
    session: { id, key: `night=${night}|filter=${filter}|exposure_s=300`, groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: null },
    locationIds: ["loc-1"],
    assetCount: 10,
    captureCount: 10,
    availability: "available",
    lastObservedAt: null,
    provisional: false,
    successors: [],
  })
  const SESSIONS = [listed("s-ha", "2026-09-30", "Ha"), listed("s-oiii", "2026-09-30", "OIII"), listed("s-24", "2026-09-24", "Ha")]

  it("groups the same sessions by night and back, changing only the display", async () => {
    mockHost((command) => {
      if (command === "library_list_sessions") return SESSIONS
      if (command === "library_session_filter_counts") return { needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0 }
      return null
    })
    const { user, router } = renderAt("/sessions")
    const table = await screen.findByRole("table")
    const dataRows = () => within(table).getAllByRole("row").filter((r) => r.querySelector('th[scope="row"]'))
    await waitFor(() => expect(dataRows()).toHaveLength(3))
    await user.click(screen.getByRole("button", { name: m.filter_bar_facet_value({ label: m.sessions_group(), value: m.sessions_group_none() }) }))
    await user.click(await screen.findByRole("menuitemradio", { name: m.sessions_group_night() }))
    await waitFor(() => expect(router.state.location.search).toMatchObject({ group: "night" }))
    expect(await within(table).findByText(m.sessions_group_night_count({ night: formatNight("2026-09-30", true), count: 2 }))).toBeInTheDocument()
    expect(within(table).getByText(m.sessions_group_night_count({ night: formatNight("2026-09-24", true), count: 1 }))).toBeInTheDocument()
    expect(dataRows()).toHaveLength(3)
    await user.click(screen.getByRole("button", { name: m.filter_bar_facet_value({ label: m.sessions_group(), value: m.sessions_group_night() }) }))
    await user.click(await screen.findByRole("menuitemradio", { name: m.sessions_group_none() }))
    await waitFor(() => expect(within(table).queryByText(m.sessions_group_night_count({ night: formatNight("2026-09-30", true), count: 2 }))).toBeNull())
    expect(dataRows()).toHaveLength(3)
  })
})

describe("Needs review queue (PIX-FR-18, J22 S1/S10)", () => {
  const listed = (id: string, night: string) => ({
    session: { id, key: `night=${night}|filter=Ha|exposure_s=300`, groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: null },
    locationIds: ["loc-1"],
    assetCount: 10,
    captureCount: 10,
    availability: "available",
    lastObservedAt: null,
    provisional: false,
    successors: [],
  })
  const SESSIONS = [listed("s-30", "2026-09-30"), listed("s-26", "2026-09-26"), listed("s-24", "2026-09-24")]
  const readiness = (ready: Record<string, string>) => (command: string, args?: unknown) => {
    if (command === "library_list_sessions") return SESSIONS
    if (command === "library_session_filter_counts") return { needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0 }
    if (command === "pix_session_intake") {
      const state = ready[String((args as { sessionId?: string } | undefined)?.sessionId)] ?? "ready"
      const base = admission({ targetConfirmed: true })
      return state === "ready" ? { ...base, blockers: [] } : { ...base, blockers: [{ blocker: "not_ready", readiness: state }] }
    }
    return null
  }

  it("lists the sessions the library reads as Needs review, asking it and no session's intake", async () => {
    const sent: SessionBrowseQuery[] = []
    const intake: string[] = []
    mockIPC((command, args) => {
      if (command === "pix_session_intake") intake.push(command)
      if (command !== "library_sessions_browse") return null
      const { query } = args as { query: SessionBrowseQuery }
      sent.push(query)
      return browseReply(query.status === "needs_review" ? [SESSIONS[0]!, SESSIONS[2]!] : SESSIONS)
    })
    renderAt("/sessions?filter=needs-review")
    const table = await screen.findByRole("table")
    await waitFor(() => expect(within(table).getAllByRole("row").filter((r) => r.querySelector('th[scope="row"]'))).toHaveLength(2))
    expect(sent[0]).toMatchObject({ status: "needs_review" })
    expect(intake).toEqual([])
  })

  it("names an empty queue", async () => {
    mockIPC((command) => (command === "library_sessions_browse" ? browseReply([]) : null))
    renderAt("/sessions?filter=needs-review")
    expect(await screen.findByText(m.sessions_empty_needs_review())).toBeInTheDocument()
  })

  it("Finish review opens the next queued session in Review", async () => {
    mockHost((command, args?: unknown) => (command === "library_session" ? librarySession() : readiness({ [SESSION_ID]: "needs_review", "s-26": "needs_review" })(command, args)))
    const { user, router } = renderAt(`/sessions/${SESSION_ID}?step=review`)
    await user.click(await screen.findByRole("button", { name: `stand-in review of ${SESSION_ID}` }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions/s-26"))
    expect(router.state.location.search).toEqual({ step: "review" })
  })

  it("Finish review on an empty queue returns to the Sessions list", async () => {
    mockHost((command, args?: unknown) => (command === "library_session" ? librarySession() : readiness({})(command, args)))
    const { user, router } = renderAt(`/sessions/${SESSION_ID}?step=review`)
    await user.click(await screen.findByRole("button", { name: `stand-in review of ${SESSION_ID}` }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions"))
  })

  it("a settled import opens the first queued session in Review", async () => {
    mockHost((command, args?: unknown) => (command === "import_status" ? importOp({ state: "settled", mode: "copy", summary: { ...importOp().summary, ready: 0, imported: 2 } }) : readiness({ "s-26": "needs_review", "s-24": "needs_review" })(command, args)))
    const { user, router } = renderAt("/import?import=imp-1&step=run")
    await user.click(await screen.findByRole("button", { name: m.import_review_first() }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions/s-26"))
  })

  it("Finish review reads past the first 500 sessions to find the queued one", async () => {
    const many = Array.from({ length: 501 }, (_, i) => listed(`s-${i}`, "2026-09-01"))
    mockHost((command, args?: unknown) => {
      if (command === "library_list_sessions") {
        const { offset, limit } = args as { offset: number; limit: number }
        return many.slice(offset, offset + limit)
      }
      if (command === "library_session") return librarySession()
      return readiness({ "s-500": "needs_review" })(command, args)
    })
    const { user, router } = renderAt(`/sessions/${SESSION_ID}?step=review`)
    await user.click(await screen.findByRole("button", { name: `stand-in review of ${SESSION_ID}` }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions/s-500"))
  })

  it("counts the Needs review option from the library's own answer", async () => {
    mockIPC((command) => (command === "library_sessions_browse" ? browseReply(SESSIONS, { facets: { status: { all: 3, needsTarget: 0, needsReview: 41, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } } }) : null))
    const { user } = renderAt("/sessions")
    await screen.findByRole("table")
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.sessions_facet_status()}`) }))
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.status_needs_review()}.*41`) })).toBeInTheDocument()
  })

  it("Finish review shows an error with a retry when an intake read fails", async () => {
    mockHost((command, args?: unknown) => {
      if (command === "library_session") return librarySession()
      if (command === "pix_session_intake" && (args as { sessionId?: string }).sessionId === "s-26") throw PERSISTENCE
      return readiness({ "s-24": "needs_review" })(command, args)
    })
    const { user, router } = renderAt(`/sessions/${SESSION_ID}?step=review`)
    await user.click(await screen.findByRole("button", { name: `stand-in review of ${SESSION_ID}` }))
    expect(await screen.findByRole("alert")).toBeInTheDocument()
    expect(router.state.location.pathname).toBe(`/sessions/${SESSION_ID}`)
  })

  it("a settled import shows an error when an intake read fails, and does not navigate", async () => {
    mockHost((command, args?: unknown) => {
      if (command === "import_status") return importOp({ state: "settled", mode: "copy", summary: { ...importOp().summary, ready: 0, imported: 2 } })
      if (command === "pix_session_intake") throw PERSISTENCE
      return readiness({})(command, args)
    })
    const { user, router } = renderAt("/import?import=imp-1&step=run")
    await user.click(await screen.findByRole("button", { name: m.import_review_first() }))
    expect(await screen.findByRole("alert")).toBeInTheDocument()
    expect(router.state.location.pathname).not.toMatch(/^\/sessions/)
  })

  it("the Needs review facet shows an error, not an empty or loading list, when the library read fails", async () => {
    mockIPC((command) => {
      if (command === "library_sessions_browse") throw PERSISTENCE
      return null
    })
    renderAt("/sessions?filter=needs-review")
    expect(await screen.findByRole("alert")).toBeInTheDocument()
    expect(screen.queryByText(m.sessions_empty_needs_review())).not.toBeInTheDocument()
  })
})

describe("Sessions › ?issues=with-issues&severity= (J38 S2)", () => {
  const sessionNamed = (id: string, night: string) => {
    const base = librarySession().detail.summary
    return { ...base, session: { ...base.session, id, key: `capture-v1|type=light|night=${night}@date-loc-noon|filter=Ha|exposure_s=300` } }
  }

  /** The library answers each severity read with the sessions its test names; the page shows them as they come. */
  function host(answerFor: (query: SessionBrowseQuery) => object[]) {
    const sent: SessionBrowseQuery[] = []
    mockIPC((command, args) => {
      if (command === "plugin:event|listen") return 1
      if (command === "library_sessions_browse") {
        const { query } = args as { query: SessionBrowseQuery }
        sent.push(query)
        return browseReply(answerFor(query))
      }
      if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      return []
    })
    return sent
  }
  const shown = async () => (await screen.findAllByRole("rowheader")).map((row) => row.textContent ?? "")

  it("asks the library for the chosen severity's own issues and shows what it returns", async () => {
    const sent = host((query) => (query.severity === "warning" ? [sessionNamed("s-drift", "2026-09-11")] : []))
    renderAt("/sessions?issues=with-issues&severity=warning")
    await waitFor(async () => expect(await shown()).toHaveLength(1))
    expect((await shown())[0]).toContain("11")
    expect(sent.filter((q) => q.sort !== undefined).at(-1)).toMatchObject({ withIssues: true, severity: "warning", libraryIssues: false })
  })

  it("adds the library's own counts when the combined entry is opened", async () => {
    const sent = host(() => [sessionNamed("s-target", "2026-09-10"), sessionNamed("s-drift", "2026-09-11")])
    renderAt("/sessions?issues=with-issues&severity=warning&library=1")
    await waitFor(async () => expect(await shown()).toHaveLength(2))
    expect(sent.filter((q) => q.sort !== undefined).at(-1)).toMatchObject({ withIssues: true, severity: "warning", libraryIssues: true })
  })
})

describe("Sessions › Add to Project reads each session's current Target", () => {
  const T_CONTAINED = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
  const T_CONFIRMED = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
  const ids = ["44444444-4444-4444-4444-444444444444", "55555555-5555-5555-5555-555555555555"] as const
  const [S4, S5] = ids

  /** Two listed sessions: `current` names each one's resolved Target; only S5 has a stored confirmed association. */
  function host(current: Record<string, string | null>, detailRevision: number | null = null) {
    const base = librarySession().detail
    const summaries = ids.map((id, i) => ({ ...base.summary, session: { ...base.summary.session, id, key: base.summary.session.key.replace("Ha", ["Ha", "OIII"][i] ?? "Ha") } }))
    const added: Record<string, unknown>[] = []
    eventHost((command, args) => {
      if (command === "library_list_sessions") return summaries
      if (command === "library_session") {
        const id = (args as { sessionId: string }).sessionId
        const summary = summaries.find((s) => s.session.id === id)
        const associations = id === S5 ? [{ sessionId: id, kind: "target", subjectId: T_CONFIRMED, state: "confirmed" }] : []
        const shown = summary && detailRevision !== null ? { ...summary, session: { ...summary.session, decisionRevision: detailRevision } } : summary
        return summary ? { ...librarySession(), detail: { ...base, summary: shown, associations }, currentTarget: current[id] ?? null } : null
      }
      if (command === "project_list") return [{ id: "p-1", name: "Cygnus", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }]
      if (command === "project_add_sessions") {
        added.push(args)
        return {}
      }
      return emptyHome(command)
    })
    return added
  }

  async function openAdd(count = 2) {
    const { user } = renderAt("/sessions")
    const rows = (await screen.findAllByRole("rowheader")).map((cell) => cell.closest("tr") as HTMLElement)
    expect(rows).toHaveLength(2)
    for (const row of rows) await user.click(within(row).getByRole("checkbox"))
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.session_add_to_project()}`) }))
    const dialog = await screen.findByRole("dialog")
    return { user, add: await within(dialog).findByRole("button", { name: m.sessions_add_count({ count }) }) }
  }

  it("adds a session whose Target only the pointing resolves, on that Target", async () => {
    const added = host({ [S4]: T_CONTAINED, [S5]: T_CONFIRMED })
    const { user, add } = await openAdd()
    await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add)
    await waitFor(() => expect(added).toHaveLength(1))
    expect(added[0]).toMatchObject({ projectId: "p-1", expectedRevision: 3, sessions: [{ sessionId: S4, targetId: T_CONTAINED }, { sessionId: S5, targetId: T_CONFIRMED }] })
  })

  it("sends the decision revision the list row shows, not a newer one a detail read returns", async () => {
    const listed = librarySession().detail.summary.session.decisionRevision
    const added = host({ [S4]: T_CONTAINED, [S5]: T_CONFIRMED }, listed + 1)
    const { user, add } = await openAdd()
    await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add)
    await waitFor(() => expect(added).toHaveLength(1))
    expect(added[0]).toMatchObject({ sessions: [{ sessionId: S4, decisionRevision: listed }, { sessionId: S5, decisionRevision: listed }] })
  })

  it("follows the list after the preview moved on: a row's Add is enabled again and sends the refreshed revision", async () => {
    let decision = 7
    const added: Record<string, unknown>[] = []
    const base = librarySession().detail
    const row = () => ({ ...base.summary, session: { ...base.summary.session, id: S4, decisionRevision: decision } })
    eventHost((command, args) => {
      if (command === "library_list_sessions") return [row()]
      if (command === "library_session") return confirmedSession("t-m81", "M 81", 8)
      if (command === "project_list") return [{ id: "p-1", name: "Cygnus", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }]
      if (command === "project_preview_session_addition") {
        // A decision made since the list read: the next list read shows it.
        decision = 8
        return { projectId: "p-1", projectRevision: 3, session: { sessionId: S4, groupingRevision: base.summary.session.groupingRevision, decisionRevision: 8 }, targetId: "t-m81", addsSubject: false, addedRig: null, note: null }
      }
      if (command === "project_add_session") {
        added.push(args)
        return { project: {}, addition: {} }
      }
      return emptyHome(command)
    })
    const { user } = renderAt("/sessions?filter=not-in-project")
    await user.click(await screen.findByRole("button", { name: /^Actions for/ }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_add_to_project()}`) }))
    await screen.findByRole("dialog")
    const add = () => screen.getByRole("button", { name: m.session_add_session() })
    await waitFor(() => expect(add()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add())
    await waitFor(() => expect(added).toHaveLength(1))
    expect(added[0]).toMatchObject({ session: { sessionId: S4, decisionRevision: 8 } })
  })

  it("adds the selected session that has a Target and leaves out the one with no Target at all (F-28)", async () => {
    const added = host({ [S4]: null, [S5]: T_CONFIRMED })
    const { user, add } = await openAdd(1)
    await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add)
    await waitFor(() => expect(added).toHaveLength(1))
    expect((added[0] as { sessions: unknown[] }).sessions).toEqual([expect.objectContaining({ sessionId: S5, targetId: T_CONFIRMED })])
  })
})

describe("Sessions location scope and per-queue row action (J19 S6, S8, S9a)", () => {
  const listed = (id: string, night: string, provisional: boolean) => ({
    session: { id, key: `night=${night}|filter=Ha|exposure_s=300`, groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: null },
    locationIds: ["loc-1"],
    assetCount: 10,
    captureCount: 10,
    availability: "available",
    lastObservedAt: null,
    provisional,
    successors: [],
  })
  const host = (list: unknown[], operations: unknown[] = []) =>
    mockHost((command) => {
      if (command === "library_list_operations") return operations
      if (command === "library_list_sessions") return list
      if (command === "library_list_locations") return [{ location: { id: "loc-1", name: "Captures", path: encode("/Astro/Captures"), role: "captures", identity: FINGERPRINT.identity, decisionRevision: 1, availability: "available", freeBytes: null, usedBytes: null, lowSpace: null, lastObservedAt: null, lifecycle: "active", volumeKind: "local" }, failure: null }]
      if (command === "library_session_filter_counts") return { needsTarget: 0, notInAnyProject: 0, needsCalibration: 0 }
      if (command === "project_list") return []
      return null
    })

  it("names the locations the totals cover and reads Provisional", async () => {
    host([listed("s-1", "2026-09-30", true), listed("s-2", "2026-09-24", false)])
    renderAt("/sessions")
    expect(await screen.findByText("2 light sessions · In Captures · 1 from an incomplete scan")).toBeInTheDocument()
    expect(await within(await screen.findByRole("table")).findAllByText("Captures")).toHaveLength(2)
  })

  it("reads Provisional while a Captures location scans, before any of its rows return", async () => {
    host([], [{ id: "op-1", state: "running", incompleteScopes: [] }])
    renderAt("/sessions")
    expect(await screen.findByText("0 light sessions · Incomplete scan")).toBeInTheDocument()
  })

  it("reads No Project on a Not in any Project row and offers Create Project… with no open Project", async () => {
    host([listed("s-1", "2026-09-12", false)])
    const { user } = renderAt("/sessions?filter=not-in-project")
    expect(await screen.findByRole("cell", { name: "No Project" })).toBeInTheDocument()
    await user.click(await screen.findByRole("button", { name: /^Actions for/ }))
    await user.click(await screen.findByRole("menuitem", { name: "Add to Project…" }))
    expect(await screen.findByText("No open Project")).toBeInTheDocument()
    expect(await screen.findByRole("button", { name: "Create Project…" })).toBeInTheDocument()
  })

  it("offers Choose Target on a Needs a Target row, not Add to Project", async () => {
    host([listed("s-1", "2026-09-24", false)])
    const { user } = renderAt("/sessions?filter=needs-target")
    await user.click(await screen.findByRole("button", { name: /^Actions for/ }))
    expect(await screen.findByRole("menuitem", { name: "Choose Target" })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: "Add to Project…" })).toBeNull()
  })

  it("offers Add to Project on a Not in any Project row, not Choose Target", async () => {
    host([listed("s-1", "2026-09-12", false)])
    const { user } = renderAt("/sessions?filter=not-in-project")
    await user.click(await screen.findByRole("button", { name: /^Actions for/ }))
    expect(await screen.findByRole("menuitem", { name: "Add to Project…" })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: "Choose Target" })).toBeNull()
  })
})

describe("Sessions list: verified duplicates (LIB-FR-22)", () => {
  const summary = () => librarySession().detail.summary
  const counts = { needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, duplicates: 2 }

  it("shows each session's verified duplicate copies and bytes, and a dash when it has none", async () => {
    const base = summary()
    const other = { ...base, session: { ...base.session, id: "22222222-2222-2222-2222-222222222222", key: "capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=OIII|exposure_s=300" } }
    eventHost((command) => {
      if (command === "library_list_sessions") return [{ ...base, duplicates: { copies: 3, bytes: 4_200_000 } }, { ...other, duplicates: null }]
      return emptyHome(command)
    })
    renderAt("/sessions")
    const rows = await screen.findAllByRole("rowheader")
    expect(screen.getByRole("columnheader", { name: "Duplicates" })).toBeInTheDocument()
    const cells = rows.map((r) => within(r.closest("tr") as HTMLElement).getAllByRole("cell").map((c) => c.textContent))
    expect(cells.flat()).toContain("3 copies · 4.2 MB")
    expect(cells.flat().filter((text) => text === "–").length).toBeGreaterThan(0)
    expect(rows).toHaveLength(2)
  })

  it("opens the session's Duplicates review from the badge", async () => {
    const base = summary()
    eventHost((command) => (command === "library_list_sessions" ? [{ ...base, duplicates: { copies: 2, bytes: 104_000_000 } }] : emptyHome(command)))
    const { user, router } = renderAt("/sessions")
    await user.click(await screen.findByRole("button", { name: "2 copies · 104 MB" }))
    await waitFor(() => expect(router.state.location.pathname).toBe(`/sessions/${SESSION_ID}/duplicates`))
  })

  it("a row click beside the badge docks the session, not the review", async () => {
    const base = summary()
    eventHost((command) => (command === "library_list_sessions" ? [{ ...base, duplicates: { copies: 2, bytes: 104_000_000 } }] : emptyHome(command)))
    const { user, router } = renderAt("/sessions")
    await user.click(await screen.findByRole("rowheader"))
    await waitFor(() => expect(router.state.location.search).toMatchObject({ open: SESSION_ID }))
    expect(router.state.location.pathname).toBe("/sessions")
  })

  it("sorts the Duplicates column on the library's browse: the sort goes to the read and the rows keep the library's order", async () => {
    const base = summary()
    const many = { ...base, duplicates: { copies: 3, bytes: 4_200_000 } }
    const none = { ...base, session: { ...base.session, id: "22222222-2222-2222-2222-222222222222", key: "capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=OIII|exposure_s=300" }, duplicates: null }
    const sorts: unknown[] = []
    mockIPC((command, args) => {
      if (command !== "library_sessions_browse") return null
      const { query } = args as { query: SessionBrowseQuery }
      // Membership reads carry no sort; only the page's own read does.
      if (query.sort) sorts.push(query.sort)
      return browseReply([many, none])
    })
    const { user } = renderAt("/sessions")
    await screen.findAllByRole("rowheader")
    await user.click(within(screen.getByRole("columnheader", { name: "Duplicates" })).getByRole("button"))
    await waitFor(() => expect(sorts.at(-1)).toMatchObject({ column: "duplicates" }))
    const rows = screen.getAllByRole("rowheader").map((r) => r.closest("tr") as HTMLElement)
    expect(within(rows[0]!).getByRole("button", { name: "3 copies · 4.2 MB" })).toBeInTheDocument()
  })

  it("Pending work hides the Duplicates rows it replaces until its own set is known", async () => {
    const base = summary()
    const { calls } = eventHost((command, args) => {
      // Home's read never answers, so Pending's membership stays unknown.
      if (command === "home_dashboard") return new Promise(() => {})
      if (command === "library_list_sessions") return (args as { filter: string | null }).filter === "duplicates" ? [{ ...base, duplicates: { copies: 2, bytes: 104_000_000 } }] : []
      return emptyHome(command)
    })
    const { router } = renderAt("/sessions?filter=duplicates")
    expect(await screen.findByRole("button", { name: "2 copies · 104 MB" })).toBeInTheDocument()
    expect(calls).not.toContain("home_dashboard")
    await act(() => router.navigate({ to: "/sessions", search: { pending: "1" } }))
    await waitFor(() => expect(calls).toContain("home_dashboard"))
    expect(screen.queryByRole("button", { name: "2 copies · 104 MB" })).toBeNull()
  })

  it("keeps the membership reads across a sort and a search while the new page loads", async () => {
    const base = summary()
    const one = { ...base, duplicates: { copies: 3, bytes: 4_200_000 } }
    // Two rows: DataTable renders a sort button only above one row.
    const two = { ...base, session: { ...base.session, id: "22222222-2222-2222-2222-222222222222", key: "capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=OIII|exposure_s=300" }, duplicates: null }
    const primary: string[] = []
    const membership: unknown[] = []
    const held: Array<() => void> = []
    let hold = false
    mockIPC((command, args) => {
      if (command !== "library_sessions_browse") return null
      const { query } = args as { query: SessionBrowseQuery }
      // A membership read names the rows' ids; the page's own read does not.
      if (query.sessionIds) {
        membership.push(query.status)
        return browseReply([])
      }
      primary.push(`${query.sort?.column}/${query.search ?? ""}`)
      if (!hold) return browseReply([one, two])
      return new Promise((resolve) => held.push(() => resolve(browseReply([one, two]))))
    })
    const { user, router } = renderAt("/sessions")
    await screen.findAllByRole("rowheader")
    await waitFor(() => expect(membership).toHaveLength(3))
    hold = true
    await user.click(within(screen.getByRole("columnheader", { name: "Duplicates" })).getByRole("button"))
    await waitFor(() => expect(held).toHaveLength(1))
    held[0]!()
    await screen.findAllByRole("rowheader")
    await act(() => router.navigate({ to: "/sessions", search: { q: "probe" }, replace: true }))
    await waitFor(() => expect(held).toHaveLength(2))
    held[1]!()
    await screen.findAllByRole("rowheader")
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)))
    expect(primary.at(0)).toBe("night/")
    expect(primary.at(-1)).toBe("duplicates/probe")
    expect(primary).toHaveLength(3)
    // The same ids on every page: no membership read repeats.
    expect(membership).toHaveLength(3)
  })

  it("offers no Assign or Dismiss on a session whose membership is being re-read for a changed list of ids", async () => {
    const base = summary()
    const at = (id: string) => ({ ...base, session: { ...base.session, id, key: `capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=Ha|exposure_s=300|n=${id}` } })
    const a = at("session-a")
    const b = at("session-b")
    const needsTarget = { id: "i1", kind: "needs-target", severity: "warning", count: 2, bytes: null, name: null, owner: { kind: "library" }, page: { kind: "sessions" }, dismissable: true, fingerprint: "fp-i1" }
    const held: Array<() => void> = []
    let searched = false
    mockIPC((command, args) => {
      if (command === "plugin:event|listen") return 1
      if (command === "library_issues") return { issues: [needsTarget], dismissed: [], counts: { danger: 0, warning: 1, info: 0 }, pages: [] }
      if (command !== "library_sessions_browse") return emptyHome(command)
      const { query } = args as { query: SessionBrowseQuery }
      if (!query.sessionIds) return searched ? browseReply([a, b]) : browseReply([a])
      const ids = query.sessionIds
      // Session A is a member of Needs a Target on the first page; once the ids change, only B is.
      const members = (status: unknown, forIds: string[]) => (status === "needs_target" ? (forIds.includes("session-b") ? [b] : [a]) : [])
      if (ids.length < 2) return browseReply(members(query.status, ids))
      return new Promise((resolve) => held.push(() => resolve(browseReply(members(query.status, ids)))))
    })
    const assign = (row: HTMLElement) => within(row).queryByRole("button", { name: new RegExp(`^${m.verb_assign()}`) })
    const rowOf = async (n: number) => (await screen.findAllByRole("rowheader"))[n]?.closest("tr") as HTMLElement
    const { user, router } = renderAt("/sessions")
    expect(await within(await rowOf(0)).findByRole("button", { name: new RegExp(`^${m.verb_assign()}`) })).toBeInTheDocument()
    searched = true
    await act(() => router.navigate({ to: "/sessions", search: { q: "probe" }, replace: true }))
    // The page's new rows are shown while all three membership reads for the new ids are held.
    await waitFor(() => expect(held).toHaveLength(3))
    const rowA = await rowOf(0)
    expect(screen.getAllByRole("rowheader")).toHaveLength(2)
    expect(assign(rowA)).toBeNull()
    await user.click(within(rowA).getAllByRole("button").at(-1) as HTMLElement)
    expect(screen.queryByRole("menuitem", { name: /^Dismiss issue/ })).toBeNull()
    await user.keyboard("{Escape}")
    for (const release of held) release()
    await waitFor(() => expect(assign(screen.getAllByRole("rowheader")[1]?.closest("tr") as HTMLElement)).not.toBeNull())
    expect(assign(screen.getAllByRole("rowheader")[0]?.closest("tr") as HTMLElement)).toBeNull()
  })

  it("Trashed hides the All and Duplicates rows while its own read is unanswered", async () => {
    const base = summary()
    const trashed = new Promise<never>(() => {})
    mockIPC((command, args) => {
      if (command !== "library_sessions_browse") return command === "plugin:event|listen" ? 1 : null
      const { query } = args as { query: SessionBrowseQuery }
      // Membership reads (rows' ids) answer empty; each filter's own read answers its row, Trashed never does.
      if (query.sessionIds) return browseReply([])
      if (query.status === "trashed") return trashed
      return browseReply([{ ...base, duplicates: query.status === "duplicates" ? { copies: 2, bytes: 104_000_000 } : { copies: 7, bytes: 104_000_000 } }])
    })
    const { router } = renderAt("/sessions")
    expect(await screen.findByRole("button", { name: "7 copies · 104 MB" })).toBeInTheDocument()
    await act(() => router.navigate({ to: "/sessions", search: { filter: "duplicates" } }))
    expect(await screen.findByRole("button", { name: "2 copies · 104 MB" })).toBeInTheDocument()
    await act(() => router.navigate({ to: "/sessions", search: { filter: "trashed" } }))
    await waitFor(() => expect(router.state.location.search).toMatchObject({ filter: "trashed" }))
    expect(screen.queryByRole("button", { name: "7 copies · 104 MB" })).toBeNull()
    expect(screen.queryByRole("button", { name: "2 copies · 104 MB" })).toBeNull()
  })

  it("the Duplicates filter reads the duplicates list and counts it", async () => {
    const base = summary()
    const { calls } = eventHost((command, args) => {
      if (command === "library_session_filter_counts") return counts
      if (command === "library_list_sessions") return args.filter === "duplicates" ? [{ ...base, duplicates: { copies: 2, bytes: 104_000_000 } }] : []
      return emptyHome(command)
    })
    renderAt("/sessions?filter=duplicates")
    expect(await screen.findByRole("button", { name: "2 copies · 104 MB" })).toBeInTheDocument()
    expect(calls).toContain("library_sessions_browse")
    expect(await screen.findByText(m.sessions_filter_duplicates())).toBeInTheDocument()
  })

  it("reads every page of the Duplicates filter, so a session past the first 500 is found and opens its review", async () => {
    const base = summary()
    const at = (n: number) => ({ ...base, session: { ...base.session, id: `00000000-0000-0000-0000-${String(n).padStart(12, "0")}`, key: `capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=Ha|exposure_s=300|n=${n === 501 ? "needle501" : n}` }, duplicates: { copies: 2, bytes: 104_000_000 } })
    const all = Array.from({ length: SESSION_PAGE + 1 }, (_, i) => at(i + 1))
    // The browse (keyset `after`) walks every page of the Duplicates set, so none of it is cut at the first 500 (the mock host reads the list at its offset/limit).
    const { calls } = eventHost((command, args) => {
      if (command === "library_session_filter_counts") return { ...counts, duplicates: all.length }
      if (command === "library_list_sessions") {
        const { filter, offset, limit } = args as { filter: string | null; offset: number; limit: number }
        return filter === "duplicates" ? all.slice(offset, offset + limit) : []
      }
      return emptyHome(command)
    })
    const { user, router } = renderAt("/sessions?filter=duplicates&q=needle501")
    await user.click(await screen.findByRole("button", { name: "2 copies · 104 MB" }))
    await waitFor(() => expect(router.state.location.pathname).toBe(`/sessions/${all[SESSION_PAGE]!.session.id}/duplicates`))
    expect(calls).toContain("library_sessions_browse")
  })

  it("walks a second browse page of the Duplicates filter, with no first-500 summary", async () => {
    const base = summary()
    const at = (n: number) => ({ ...base, session: { ...base.session, id: `00000000-0000-0000-0000-${String(n).padStart(12, "0")}`, key: `capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=Ha|exposure_s=300|n=${n}` }, duplicates: { copies: 2, bytes: 104_000_000 } })
    const all = Array.from({ length: SESSION_PAGE + 1 }, (_, i) => at(i + 1))
    const { calls } = eventHost((command, args) => {
      if (command === "library_session_filter_counts") return { ...counts, duplicates: all.length }
      if (command === "library_list_sessions") {
        const { filter, offset, limit } = args as { filter: string | null; offset: number; limit: number }
        return filter === "duplicates" ? all.slice(offset, offset + limit) : []
      }
      return emptyHome(command)
    })
    renderAt("/sessions?filter=duplicates")
    await waitFor(() => expect(calls.filter((c) => c === "library_sessions_browse").length).toBeGreaterThanOrEqual(2))
    expect(await screen.findByText(m.sessions_light_count({ count: all.length }))).toBeInTheDocument()
    expect(screen.queryByText(m.sessions_first_count({ count: SESSION_PAGE }))).toBeNull()
  })

  it("reads a factual empty state when no session has duplicates", async () => {
    eventHost((command) => (command === "library_session_filter_counts" ? { ...counts, duplicates: 0 } : emptyHome(command)))
    renderAt("/sessions?filter=duplicates")
    expect(await screen.findByText(m.sessions_empty_duplicates())).toBeInTheDocument()
  })
})

describe("Duplicates review (LIB-FR-22, J38 S11)", () => {
  const where = (id: string, name: string) => ({ location: { id, name, path: encode(`/Astro/${name}`), role: "captures", identity: FINGERPRINT.identity, decisionRevision: 1, availability: "available", freeBytes: null, usedBytes: null, lowSpace: null, lastObservedAt: null, lifecycle: "active", volumeKind: "local" }, failure: null })
  const copy = (assetId: string, locationId: string, path: string) => ({ sha256: `sha-${path}`, assetId, locationId, relativePath: encode(path), sizeBytes: 52_000_000, availability: "available" })
  const group = (name: string, own: string) => ({ sha256: `sha-${name}`, sizeBytes: 52_000_000, copies: [copy(own, "loc-t7", `M33/${name}.fits`), copy(`${own}-spare`, "loc-spare", `M33/${name}.fits`)] })

  function host(groups: unknown) {
    const session = librarySession()
    session.detail.summary.session.assetIds = ["m1", "m2"]
    return eventHost((command) => {
      if (command === "library_session") return session
      if (command === "library_session_duplicates") return groups
      if (command === "library_list_locations") return [where("loc-t7", "Astro-T7 captures"), where("loc-spare", "Spare captures")]
      return emptyHome(command)
    })
  }

  it("lists each group with every copy's location, and offers no keeper and no removal", async () => {
    const { calls } = host([group("M-1", "m1"), group("M-2", "m2")])
    renderAt(`/sessions/${SESSION_ID}/duplicates`)
    expect(await screen.findByRole("heading", { name: "Duplicates review" })).toBeInTheDocument()
    for (const name of ["M-1", "M-2"]) {
      const table = await screen.findByRole("table", { name: `${name}.fits` })
      const rows = within(table).getAllByRole("rowheader").map((cell) => cell.textContent)
      expect(rows).toEqual(["Astro-T7 captures", "Spare captures"])
      expect(within(table).getAllByText(`M33/${name}.fits`)).toHaveLength(2)
    }
    expect(screen.queryByRole("button", { name: /keep|trash|remove|move/i })).toBeNull()
    expect(calls.filter((command) => command.includes("cleanup") || command.includes("trash"))).toEqual([])
  })

  it("reads no duplicates when the session has none", async () => {
    host([])
    renderAt(`/sessions/${SESSION_ID}/duplicates`)
    expect(await screen.findByText("No duplicates")).toBeInTheDocument()
  })
})
