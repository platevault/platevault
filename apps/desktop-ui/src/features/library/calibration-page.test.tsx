/**
 * Calibration › master detail (J11 S6): a mis-assigned master is replaced
 * from the right master's page by assigning it to the session.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within, act } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { sessionLabel } from "@/components/domain/session-label"
import { m } from "@/lib/i18n"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const master = (id: string, name: string, kind: string, hidden = false) => ({
  input: { form: "master", masterId: id, revision: 2 },
  kind,
  form: "master",
  group: { kind, camera: "ASI2600MM", gain: null, offset: null, channel: null, dimensions: null, binning: null },
  evidence: { values: {}, confirmedEquipment: null },
  missing: [],
  state: { availability: "available", members: 1, availableMembers: 1, excludedMembers: 0, superseded: false, hidden },
  master: { basis: "imagetyp", stackCount: 30, detector: "d" },
  origin: null,
  provenance: { origin: { kind: "location", locationId: "l", locationName: "Cal", relativePath: path(`darks/${name}`) } },
  reusable: true,
  locationIds: [],
  memberAssets: [],
  ageDays: null,
  old: false,
  cameraConflict: [],
})
const SHA = "ab12cd34".repeat(8)
const trashFile = (name: string, supported: boolean) => ({ masterId: "m-new", path: path(`/lib/darks/${name}`), identity: { device: 1, inode: 2 }, sizeBytes: 2048, sha256: SHA, support: supported ? { support: "supported" } : { support: "unsupported", reason: "no_trash", detail: "x" } })
const libraryError = (code: string, masterRefusal: unknown = null) => ({ code, identity: "m-new", scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal, refused: [] })
const SESSION = "11111111-1111-1111-1111-111111111111"
const summary = { session: { id: SESSION, key: "night=2026-10-01|filter=OIII|exposure_s=300", framing: null }, captureCount: 12, availability: "available", provisional: false }
const pinned = (id: string) => ({ state: "pinned", origin: "user", target: { input: { form: "master", masterId: id, revision: 1 }, captured: null, files: [], evaluation: {} } })

/** A button that is off, natively or by aria. */
const isOff = (button: HTMLElement) => button.hasAttribute("disabled") || button.getAttribute("aria-disabled") === "true"

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
})

interface World {
  sessions?: unknown[]
  masters?: unknown[]
  admission?: (sessionId: string) => unknown
  /** The refusal Hide answers with, in place of hiding the master. */
  hideRefusal?: unknown
  /** The refusal Restore answers with, in place of restoring the master. */
  restoreRefusal?: unknown
  /** Runs just before a refusal, as another client's write that made it. */
  beforeRefusal?: () => void
  /** What the library reports as using a master across all its versions; by default the sessions whose admission pins it. */
  use?: (masterId: string) => unknown
  /** The refusal the Move to Trash review answers with, in place of the review. */
  trashRefusal?: unknown
  /** The review's digest; Move to Trash writes it back. */
  trashDigest?: string
  /** The review's files; by default one the OS Trash supports. */
  trashFiles?: unknown[]
  /** The refusal Resolve answers with, in place of recording the camera. */
  resolveRefusal?: unknown
  /** Runs when Resolve records, as the library would stop reporting the conflict. */
  onResolve?: () => void
  /** What matching offers the open master to the session, read at each Assign and Confirm. */
  offers?: { current: unknown[] }
  /** The Import masters preview row Add version reads for the one file it picks. */
  versionFile?: { status: unknown }
}

const intake = (dark: unknown) => ({ calibration: { sessionId: SESSION, generation: 7, matchingPending: false, dark, flat: { state: "unresolved" }, bias: { state: "unresolved" } } })

function open(calls: Record<string, unknown>[], world: World = {}, at = "/calibration?master=m-new") {
  const masters = world.masters ?? [master("m-old", "old-dark.fits", "dark"), master("m-new", "right-dark.fits", "dark")]
  const sessions = world.sessions ?? [summary]
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    const page = (rows: unknown[]) => rows.slice(fields.offset as number, (fields.offset as number) + (fields.limit as number))
    if (command === "calibration_list_inputs") return page(masters.filter((row) => fields.showHidden === true || !(row as ReturnType<typeof master>).state.hidden))
    if (command === "calibration_hide_master" || command === "calibration_restore_master") {
      calls.push({ command, ...fields })
      const refusal = command === "calibration_hide_master" ? world.hideRefusal : world.restoreRefusal
      if (refusal) {
        world.beforeRefusal?.()
        return Promise.reject(refusal)
      }
      const row = masters.find((r) => (r as ReturnType<typeof master>).input.masterId === fields.masterId) as ReturnType<typeof master>
      row.state.hidden = command === "calibration_hide_master"
      return command === "calibration_hide_master" ? [] : null
    }
    if (command === "calibration_trash_master_review") {
      if (world.trashRefusal) return Promise.reject(world.trashRefusal)
      return { masterId: fields.masterId, files: world.trashFiles ?? [trashFile("right-dark.fits", true)], sessions: [SESSION], digest: world.trashDigest ?? "d1" }
    }
    if (command === "calibration_trash_master") {
      calls.push({ command, ...fields })
      return { masterId: fields.masterId, moved: ["/x"], remaining: [], releasedSessions: [] }
    }
    if (command === "calibration_resolve_master_camera") {
      calls.push({ command, ...fields })
      if (world.resolveRefusal) return Promise.reject(world.resolveRefusal)
      world.onResolve?.()
      return null
    }
    if (command === "calibration_master_use") {
      if (world.use) return world.use(fields.masterId as string)
      // The usage read is its own IPC: it awaits each admission fixture and counts a rejected one as not pinned, so a rejecting admission fixture is always handled here.
      return (async () => {
        const pinsIt = async (id: string) => {
          const read = await Promise.resolve(world.admission ? world.admission(id) : intake(pinned("m-old"))).catch(() => null)
          const dark = (read as ReturnType<typeof intake> | null)?.calibration.dark as ReturnType<typeof pinned> | undefined
          return dark?.state === "pinned" && dark.target.input.masterId === fields.masterId
        }
        const pins = await Promise.all((sessions as (typeof summary)[]).map(async (s) => ((await pinsIt(s.session.id)) ? s.session.id : null)))
        return { projects: [], sessions: pins.filter((id) => id !== null) }
      })()
    }
    if (command === "library_list_locations") return [{ location: { id: "loc-cal", name: "Cal", path: path("/cal"), role: "calibration", lifecycle: "active", availability: "available" }, failure: null }]
    if (command === "calibration_import_masters_pick") return [path("/in/v2.fits"), path("/in/other.fits")]
    if (command === "calibration_import_masters_preview")
      return (fields.picks as { path: unknown }[]).map((pick) => ({ path: pick.path, fileName: "v2.fits", kind: "dark", camera: "ASI2600MM", gain: null, offset: null, setTemperatureC: null, exposureSeconds: null, status: world.versionFile?.status, chooseCamera: [], receiving: { usedFor: [], suggestedFor: [], alsoUseFor: [], betterFor: [] } }))
    if (command === "calibration_import_masters_confirm") {
      calls.push({ command, ...fields })
      return [{ path: path("/in/v2.fits"), outcome: { outcome: "imported_version", masterId: "m-v2", of: "m-new" } }]
    }
    if (command === "library_list_sessions") return page(sessions)
    if (command === "pix_session_intake") return world.admission ? world.admission(fields.sessionId as string) : intake(pinned("m-old"))
    if (command === "calibration_candidates") return world.offers?.current ?? []
    if (command === "calibration_reassign" || command === "calibration_unassign") {
      calls.push({ command, ...fields })
      return {}
    }
    return null
  })
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch("/calibration") })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: [at] }) })
  const client = createQueryClient()
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return client
}

// The offer matching makes of m-new to the session: every check passes, plus the cautions it carries.
const offer = (cautions: unknown[]) => ({ target: { input: { form: "master", masterId: "m-new", revision: 2 }, captured: "2026-09-10", files: [], evaluation: { verdict: "compatible", evidence: [], criteria: [] } }, cautions })
const rotation = { caution: "rotation_warning", degrees: "4" }
const outside = { caution: "outside_window", days: 31, window: 30 }

const sessionAt = (i: number) => ({ ...summary, session: { ...summary.session, id: `s-${i}`, key: `night=2026-10-01|filter=F${i}|exposure_s=300` } })

describe("Calibration masters", () => {
  it("Add version previews one picked file against the open master and adds it as a version, with no Update notice (CAL-AC-16)", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { versionFile: { status: { status: "new_version", masterId: "m-new" } } })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(within(panel).getByRole("button", { name: `${m.calibration_add_version()}…` }))
    const dialog = await screen.findByRole("dialog")
    await userEvent.click(within(dialog).getByRole("button", { name: new RegExp(`^${m.calibration_add_version_choose_file()}`) }))
    expect(await within(dialog).findByText(m.status_new_version())).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole("button", { name: new RegExp(`^${m.calibration_add_version()}`) }))
    await waitFor(() => expect(calls).toHaveLength(1))
    // One file only, even though the picker returned two; no session is written.
    expect((calls[0]!.picks as { path: { display: string } }[]).map((p) => p.path.display)).toEqual(["/in/v2.fits"])
    expect(await screen.findByText(m.calibration_add_version_added({ master: "right-dark.fits" }))).toBeInTheDocument()
    expect(calls.map((c) => c.command)).toEqual(["calibration_import_masters_confirm"])
  })

  it("Add version names a file that matches another master or none as not compatible and cannot add it", async () => {
    for (const status of [{ status: "new" }, { status: "new_version", masterId: "m-old" }]) {
      const calls: Record<string, unknown>[] = []
      open(calls, { versionFile: { status } })
      const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
      await userEvent.click(within(panel).getByRole("button", { name: `${m.calibration_add_version()}…` }))
      const dialog = await screen.findByRole("dialog")
      await userEvent.click(within(dialog).getByRole("button", { name: new RegExp(`^${m.calibration_add_version_choose_file()}`) }))
      expect(await within(dialog).findByText(m.calibration_add_version_incompatible())).toBeInTheDocument()
      expect(isOff(within(dialog).getByRole("button", { name: new RegExp(`^${m.calibration_add_version()}`) }))).toBe(true)
      expect(calls).toEqual([])
      cleanup()
      clearMocks()
    }
  })

  it("opens the right master's detail and assigns it over the session's current master", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { offers: { current: [offer([])] } })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    // The session carries the old master for the dark kind.
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText("old-dark.fits")).toBeInTheDocument())
    await userEvent.click(within(row).getByRole("button", { name: "Assign" }))
    await waitFor(() => expect(calls).toHaveLength(1))
    // A clean offer needs no review: it is written at once with no cautions.
    expect(calls[0]).toMatchObject({ sessionId: SESSION, kind: "dark", input: { form: "master", masterId: "m-new", revision: 2 }, expectedGeneration: 7, cautions: [] })
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
  })

  it("reviews a cautioned offer first and writes exactly the cautions it showed on Confirm", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { offers: { current: [offer([rotation])] } })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText("old-dark.fits")).toBeInTheDocument())
    await userEvent.click(within(row).getByRole("button", { name: "Assign" }))
    const review = await screen.findByRole("alertdialog")
    expect(within(review).getAllByText(m.calibration_caution_rotation({ degrees: "4" }), { exact: false }).length).toBeGreaterThan(0)
    // Nothing is written before Confirm.
    expect(calls).toEqual([])
    await userEvent.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]).toMatchObject({ command: "calibration_reassign", sessionId: SESSION, kind: "dark", input: { form: "master", masterId: "m-new", revision: 2 }, expectedGeneration: 7, cautions: [rotation] })
  })

  it("does not write cautions that changed while the review was open: it shows them and waits for another Confirm", async () => {
    const calls: Record<string, unknown>[] = []
    const offers = { current: [offer([rotation])] as unknown[] }
    const client = open(calls, { offers })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText("old-dark.fits")).toBeInTheDocument())
    await userEvent.click(within(row).getByRole("button", { name: "Assign" }))
    const review = await screen.findByRole("alertdialog")
    // Another caution joins the offer while the review is open.
    offers.current = [offer([rotation, outside])]
    await act(() => client.invalidateQueries({ queryKey: ["library", "calibrationCandidates"] }))
    await userEvent.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(within(screen.getByRole("alertdialog")).getByText(m.calibration_choices_review_changed())).toBeInTheDocument())
    expect(calls).toEqual([])
    // A fresh Confirm on the cautions now shown writes those.
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]).toMatchObject({ command: "calibration_reassign", expectedGeneration: 7, cautions: [rotation, outside] })
  })

  it("refuses an offer whose cautions changed before Confirm reached the library, writing nothing", async () => {
    const calls: Record<string, unknown>[] = []
    const offers = { current: [offer([rotation])] as unknown[] }
    open(calls, { offers })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText("old-dark.fits")).toBeInTheDocument())
    await userEvent.click(within(row).getByRole("button", { name: "Assign" }))
    const review = await screen.findByRole("alertdialog")
    // The change lands without any refetch the dialog could see: the write path reads the offer again itself.
    offers.current = [offer([outside])]
    await userEvent.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(within(screen.getByRole("alertdialog")).getByRole("alert")).toBeInTheDocument())
    expect(calls).toEqual([])
  })

  it("names a suggestion as a suggestion, not as the session's master", async () => {
    open([], { admission: () => intake({ state: "suggested", target: pinned("m-old").target }) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText("old-dark.fits (needs confirming)")).toBeInTheDocument())
  })

  it("shows a failed admission read as an error, not as None", async () => {
    open([], { admission: () => Promise.reject({ code: "persistence_failure", message: "catalog unreadable" }) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText(/couldn't/)).toBeInTheDocument())
    expect(within(row).queryByRole("button", { name: "Assign" })).not.toBeInTheDocument()
    expect(within(row).queryByText("None")).not.toBeInTheDocument()
  })

  it("removes the session's pin of the open master", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, {}, "/calibration?master=m-old")
    const panel = await screen.findByRole("complementary", { name: "old-dark.fits" })
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await userEvent.click(await within(row).findByRole("button", { name: "Remove" }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]).toMatchObject({ command: "calibration_unassign", sessionId: SESSION, kind: "dark", expectedGeneration: 7 })
  })

  it("lists the sessions and masters past the first page", async () => {
    const sessions = Array.from({ length: 501 }, (_, i) => sessionAt(i))
    const masters = [...Array.from({ length: 500 }, (_, i) => master(`m-${i}`, `dark-${i}.fits`, "dark")), master("m-new", "right-dark.fits", "dark")]
    open([], { sessions, masters, admission: (id) => intake(id === "s-500" ? pinned("m-new") : { state: "unresolved" }) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" }, { timeout: 10000 })
    await waitFor(() => expect(within(panel).getByText("Used by").parentElement?.textContent).toMatch(/F500/), { timeout: 10000 })
  }, 30000)

  it("hides the open master after a confirmation and moves it to the Hidden list", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls)
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(within(panel).getByRole("button", { name: `${m.calibration_hide_master()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    expect(within(dialog).getByText(m.calibration_hide_master_title({ name: "right-dark.fits" }))).toBeInTheDocument()
    // Nothing is written before Confirm.
    expect(calls).toEqual([])
    await userEvent.click(within(dialog).getByRole("button", { name: m.calibration_hide_master() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_hide_master", masterId: "m-new" }]))
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "right-dark.fits" })).not.toBeInTheDocument())
    await userEvent.click(screen.getByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    expect(await screen.findByRole("row", { name: /right-dark\.fits/ })).toBeInTheDocument()
  })

  it("names the sessions the master is pinned on in the Hide confirmation", async () => {
    open([], {}, "/calibration?master=m-old")
    const panel = await screen.findByRole("complementary", { name: "old-dark.fits" })
    await waitFor(() => expect(within(panel).getByText("Used by").parentElement?.textContent).toMatch(/OIII/))
    await userEvent.click(within(panel).getByRole("button", { name: `${m.calibration_hide_master()}…` }))
    expect(within(await screen.findByRole("alertdialog")).getByText(/OIII/)).toBeInTheDocument()
  })

  it("lists hidden masters with Restore, which restores one and returns it to the Masters list", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { masters: [master("m-old", "old-dark.fits", "dark", true), master("m-new", "right-dark.fits", "dark")] }, "/calibration")
    await screen.findByRole("row", { name: /right-dark\.fits/ })
    expect(screen.queryByRole("row", { name: /old-dark\.fits/ })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    const row = await screen.findByRole("row", { name: /old-dark\.fits/ })
    await userEvent.click(within(row).getByRole("button", { name: m.verb_restore() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_restore_master", masterId: "m-old" }]))
    await waitFor(() => expect(screen.getByText(m.calibration_nothing_hidden())).toBeInTheDocument())
    await userEvent.click(screen.getByRole("tab", { name: /Masters/ }))
    expect(await screen.findByRole("row", { name: /old-dark\.fits/ })).toBeInTheDocument()
  })

  it("badges only an old master with its age in days (CAL-AC-17)", async () => {
    const old = { ...master("m-d", "old-dark.fits", "dark"), ageDays: 120, old: true }
    const fresh = { ...master("m-b", "new-bias.fits", "bias"), ageDays: 30, old: false }
    const flat = { ...master("m-f", "flat.fits", "flat"), ageDays: null, old: false }
    open([], { masters: [old, fresh, flat] }, "/calibration")
    const row = await screen.findByRole("row", { name: /old-dark/ })
    expect(within(row).getByText(m.flow_master_old({ n: 120 }))).toBeInTheDocument()
    expect(screen.getAllByText(/^Old ·/)).toHaveLength(1)
  })
  it("says Nothing hidden when no master is hidden", async () => {
    open([], {}, "/calibration")
    await userEvent.click(await screen.findByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    expect(await screen.findByText(m.calibration_nothing_hidden())).toBeInTheDocument()
  })

  it("moves the open master to the Trash after a confirmation, writing the review's digest", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { trashDigest: "d9" })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.common_move_to_trash()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    expect(within(dialog).getByText(m.run_trash_title({ name: "right-dark.fits" }))).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_trash_master", masterId: "m-new", digest: "d9" }]))
  })

  it("lists each file with its SHA-256 and the pinned sessions before it moves anything", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { trashFiles: [trashFile("right-dark.fits", true), trashFile("right-dark-2.fits", true)] })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.common_move_to_trash()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    expect(await within(dialog).findByText("right-dark-2.fits")).toBeInTheDocument()
    expect(dialog.textContent?.split(SHA).length).toBe(3)
    expect(dialog.textContent).toContain(m.calibration_sessions_need_again({ count: "1", sessions: sessionLabel(m, summary.session as never) }))
    expect(calls).toEqual([])
  })

  it("holds the confirmation and flags a file the OS Trash cannot take", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { trashFiles: [trashFile("right-dark.fits", true), trashFile("right-dark-2.fits", false)] })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.common_move_to_trash()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    expect(await within(dialog).findByText(new RegExp(m.reason_trash_unsupported()))).toBeInTheDocument()
    expect(dialog.textContent).toContain(m.calibration_trash_master_unsupported({ count: "1" }))
    await waitFor(() => expect(isOff(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))).toBe(true))
    expect(calls).toEqual([])
  })

  it("keeps Move to Trash off and names the Project that refuses it", async () => {
    const calls: Record<string, unknown>[] = []
    const refusal = libraryError("invalid_input", { reason: "used_by_project", master: "m-new", projects: ["NGC 7000"] })
    open(calls, { trashRefusal: refusal })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const button = await within(panel).findByRole("button", { name: new RegExp(m.common_move_to_trash()) })
    await waitFor(() => expect(isOff(button)).toBe(true))
    expect(calls).toEqual([])
  })

  it("names the Projects that refuse a Hide", async () => {
    const calls: Record<string, unknown>[] = []
    const refusal = { code: "invalid_input", identity: "m-new", scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: { reason: "used_by_project", master: "m-new", projects: ["NGC 7000", "M 31"] }, refused: [] }
    open(calls, { hideRefusal: refusal })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(within(panel).getByRole("button", { name: `${m.calibration_hide_master()}…` }))
    await userEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.calibration_hide_master() }))
    expect(await screen.findByText(m.calibration_hide_refused({ projects: "NGC 7000, M 31" }))).toBeInTheDocument()
    expect(screen.getByRole("complementary", { name: "right-dark.fits" })).toBeInTheDocument()
  })
  // astro_plan-m3ikd: a master whose records name different cameras shows them, and the user records one.
  const conflicted = () => ({ ...master("m-new", "right-dark.fits", "dark"), cameraConflict: [{ cameraId: "cam-a", name: "ASI2600MM" }, { cameraId: "cam-b", name: "ASI294MM" }] })
  it("shows the conflicting cameras and records the one the user picks", async () => {
    const calls: Record<string, unknown>[] = []
    const row = conflicted()
    open(calls, { masters: [master("m-old", "old-dark.fits", "dark"), row], onResolve: () => (row.cameraConflict = []) }, "/calibration")
    const line = await screen.findByRole("row", { name: /right-dark\.fits/ })
    expect(within(line).getByText("ASI2600MM / ASI294MM")).toBeInTheDocument()
    expect(within(line).getByRole("note", { name: m.info_tip_name({ label: "ASI2600MM / ASI294MM", tip: m.calibration_camera_conflict_hint() }) })).toBeInTheDocument()
    const clean = screen.getByRole("row", { name: /old-dark\.fits/ })
    expect(within(clean).queryByRole("button", { name: m.actions_for({ name: "old-dark.fits" }) })).not.toBeInTheDocument()
    await userEvent.click(within(line).getByRole("button", { name: m.actions_for({ name: "right-dark.fits" }) }))
    await userEvent.click(await screen.findByRole("menuitem", { name: m.calibration_resolve_camera({ camera: "ASI294MM" }) }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_resolve_master_camera", masterId: "m-new", cameraId: "cam-b" }]))
    await waitFor(() => expect(within(screen.getByRole("row", { name: /right-dark\.fits/ })).queryByText(/ASI294MM/)).not.toBeInTheDocument())
    expect(within(screen.getByRole("row", { name: /right-dark\.fits/ })).getByText("ASI2600MM")).toBeInTheDocument()
  })

  it.each([
    ["no_camera_conflict", m.calibration_no_camera_conflict()],
    ["camera_outside_conflict", m.calibration_camera_outside_conflict()],
  ])("words a %s refusal and keeps the conflict shown", async (reason, words) => {
    const calls: Record<string, unknown>[] = []
    open(calls, { masters: [conflicted()], resolveRefusal: libraryError("invalid_input", { reason, master: "m-new", projects: [] }) }, "/calibration")
    const line = await screen.findByRole("row", { name: /right-dark\.fits/ })
    await userEvent.click(within(line).getByRole("button", { name: m.actions_for({ name: "right-dark.fits" }) }))
    await userEvent.click(await screen.findByRole("menuitem", { name: m.calibration_resolve_camera({ camera: "ASI2600MM" }) }))
    expect(await screen.findByText(words)).toBeInTheDocument()
    expect(within(await screen.findByRole("row", { name: /right-dark\.fits/ })).getByText("ASI2600MM / ASI294MM")).toBeInTheDocument()
  })
  // RES-AC-29, CAL-FR-16: a master a Closed or Archived Project generated is refused on Hide and on Restore, with the reason; it keeps its state.
  it.each([
    ["project_closed", m.status_closed()],
    ["project_archived", m.status_archived()],
  ])("names the %s reason when Hide and Restore are refused", async (reason, state) => {
    const refusal = libraryError("invalid_input", { reason, master: "m-new", projects: ["NGC 7000"] })
    const expected = m.calibration_project_locked({ project: "NGC 7000", state })
    const calls: Record<string, unknown>[] = []
    open(calls, { hideRefusal: refusal })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.calibration_hide_master()}…` }))
    await userEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.calibration_hide_master() }))
    expect(await screen.findByText(expected)).toBeInTheDocument()
    expect(calls).toEqual([{ command: "calibration_hide_master", masterId: "m-new" }])
    expect(await screen.findByRole("row", { name: /right-dark\.fits/ })).toBeInTheDocument()
    cleanup()
    clearMocks()

    const hidden = [master("m-old", "old-dark.fits", "dark", true)]
    const restoreCalls: Record<string, unknown>[] = []
    open(restoreCalls, { masters: hidden, restoreRefusal: libraryError("invalid_input", { reason, master: "m-old", projects: ["NGC 7000"] }) }, "/calibration")
    await userEvent.click(await screen.findByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    await userEvent.click(await screen.findByRole("button", { name: m.verb_restore() }))
    expect(await screen.findByText(expected)).toBeInTheDocument()
    expect(restoreCalls).toEqual([{ command: "calibration_restore_master", masterId: "m-old" }])
    expect(await screen.findByRole("row", { name: /old-dark\.fits/ })).toBeInTheDocument()
  })

  // r1 (a): a session pinned to another version of the master still shows in Hide's confirmation.
  it("names a session pinned on a sibling version in the Hide confirmation", async () => {
    open([], { admission: () => intake(pinned("m-old-v2")), use: () => ({ projects: [], sessions: [SESSION] }) }, "/calibration?master=m-old")
    const panel = await screen.findByRole("complementary", { name: "old-dark.fits" })
    const hideButton = await within(panel).findByRole("button", { name: `${m.calibration_hide_master()}…` })
    await userEvent.click(hideButton)
    expect(within(await screen.findByRole("alertdialog")).getByText(/OIII/)).toBeInTheDocument()
  })

  // r1 (b): Hide stays off until the usage read has succeeded.
  it("keeps Hide off while the usage read is pending, then names the sessions it returns", async () => {
    const calls: Record<string, unknown>[] = []
    let release = () => {}
    open(calls, { use: () => new Promise((resolve) => (release = () => resolve({ projects: [], sessions: [SESSION] }))) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    const hideButton = await within(panel).findByRole("button", { name: new RegExp(m.calibration_hide_master()) })
    expect(isOff(hideButton)).toBe(true)
    await userEvent.click(hideButton)
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
    expect(calls).toEqual([])
    await act(async () => release())
    await waitFor(() => expect(isOff(within(panel).getByRole("button", { name: new RegExp(m.calibration_hide_master()) }))).toBe(false))
    await userEvent.click(within(panel).getByRole("button", { name: `${m.calibration_hide_master()}…` }))
    expect(within(await screen.findByRole("alertdialog")).getByText(/OIII/)).toBeInTheDocument()
  })

  it("keeps Hide off and shows the error when the usage read fails", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { use: () => Promise.reject({ code: "persistence_failure", message: "catalog unreadable" }) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await waitFor(() => expect(screen.getAllByText(/couldn.t/).length).toBeGreaterThan(0))
    const hideButton = within(panel).getByRole("button", { name: new RegExp(m.calibration_hide_master()) })
    expect(isOff(hideButton)).toBe(true)
    await userEvent.click(hideButton)
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
    expect(calls).toEqual([])
  })

  // r2 (a): the dialog keeps the action from when it opened, so Confirm and Retry read the usage again and write only on a read that succeeded.
  it("writes nothing on Confirm when the usage read fails after the dialog opened", async () => {
    const calls: Record<string, unknown>[] = []
    const world = { failing: false }
    open(calls, { use: () => (world.failing ? Promise.reject({ code: "persistence_failure", message: "catalog unreadable" }) : { projects: [], sessions: [SESSION] }) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.calibration_hide_master()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    world.failing = true
    await userEvent.click(within(dialog).getByRole("button", { name: m.calibration_hide_master() }))
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument()
    expect(within(dialog).getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(calls).toEqual([])
  })

  it("writes nothing on Retry when the usage refresh after a retryable Hide failure failed", async () => {
    const calls: Record<string, unknown>[] = []
    const world = { failing: false }
    const retryable = { ...libraryError("persistence_failure"), retry: "retry" }
    open(calls, {
      use: () => (world.failing ? Promise.reject({ code: "persistence_failure", message: "catalog unreadable" }) : { projects: [], sessions: [SESSION] }),
      hideRefusal: retryable,
      beforeRefusal: () => void (world.failing = true),
    })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.calibration_hide_master()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    await userEvent.click(within(dialog).getByRole("button", { name: m.calibration_hide_master() }))
    await waitFor(() => expect(calls).toHaveLength(1))
    await userEvent.click(await within(dialog).findByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(within(dialog).getByRole("alert")).toHaveTextContent(m.action_failure_unreachable()))
    expect(calls).toHaveLength(1)
  })

  // r3: a fresh read that holds a session the dialog did not show writes nothing, shows it, and needs another Confirm.
  it("shows a session pinned after the dialog opened and writes only on the next Confirm", async () => {
    const calls: Record<string, unknown>[] = []
    const world = { pinned: false }
    open(calls, { use: () => ({ projects: [], sessions: world.pinned ? [SESSION] : [] }) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.calibration_hide_master()}…` }))
    const dialog = await screen.findByRole("alertdialog")
    expect(within(dialog).queryByText(/OIII/)).not.toBeInTheDocument()
    world.pinned = true
    await userEvent.click(within(dialog).getByRole("button", { name: m.calibration_hide_master() }))
    expect(await within(dialog).findByText(/OIII/)).toBeInTheDocument()
    expect(calls).toEqual([])
    await userEvent.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_hide_master", masterId: "m-new" }]))
  })

  // r1 (c): a refused repeat reads the lists again, so the row shows what the library holds.
  it("reads the lists again when Hide is refused as already hidden", async () => {
    const masters = [master("m-old", "old-dark.fits", "dark"), master("m-new", "right-dark.fits", "dark")]
    const alreadyHidden = libraryError("invalid_input", { reason: "already_hidden", master: "m-new", projects: [] })
    open([], { masters, hideRefusal: alreadyHidden, beforeRefusal: () => void ((masters[1] as ReturnType<typeof master>).state.hidden = true) })
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    await userEvent.click(await within(panel).findByRole("button", { name: `${m.calibration_hide_master()}…` }))
    await userEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: m.calibration_hide_master() }))
    await waitFor(() => expect(screen.queryByRole("row", { name: /right-dark\.fits/ })).not.toBeInTheDocument())
    await userEvent.click(screen.getByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    expect(await screen.findByRole("row", { name: /right-dark\.fits/ })).toBeInTheDocument()
  })

  it("reads the lists again when Restore is refused because another client restored it", async () => {
    const masters = [master("m-old", "old-dark.fits", "dark", true), master("m-new", "right-dark.fits", "dark")]
    const notHidden = libraryError("invalid_input")
    open([], { masters, restoreRefusal: notHidden, beforeRefusal: () => void ((masters[0] as ReturnType<typeof master>).state.hidden = false) }, "/calibration")
    await userEvent.click(await screen.findByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    const row = await screen.findByRole("row", { name: /old-dark\.fits/ })
    await userEvent.click(within(row).getByRole("button", { name: m.verb_restore() }))
    await waitFor(() => expect(screen.getByText(m.calibration_nothing_hidden())).toBeInTheDocument())
    await userEvent.click(screen.getByRole("tab", { name: /Masters/ }))
    expect(await screen.findByRole("row", { name: /old-dark\.fits/ })).toBeInTheDocument()
  })
})
