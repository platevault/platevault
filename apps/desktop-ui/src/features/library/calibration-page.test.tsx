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
import { m } from "@/lib/i18n"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [], display })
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
})
const SESSION = "11111111-1111-1111-1111-111111111111"
const summary = { session: { id: SESSION, key: "night=2026-10-01|filter=OIII|exposure_s=300", framing: null }, captureCount: 12, availability: "available", provisional: false }
const pinned = (id: string) => ({ state: "pinned", origin: "user", target: { input: { form: "master", masterId: id, revision: 1 }, captured: null, files: [], evaluation: {} } })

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
  /** What matching offers the open master to the session, read at each Assign and Confirm. */
  offers?: { current: unknown[] }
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
      if (world.hideRefusal) return Promise.reject(world.hideRefusal)
      const row = masters.find((r) => (r as ReturnType<typeof master>).input.masterId === fields.masterId) as ReturnType<typeof master>
      row.state.hidden = command === "calibration_hide_master"
      return command === "calibration_hide_master" ? [] : null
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

  it("says Nothing hidden when no master is hidden", async () => {
    open([], {}, "/calibration")
    await userEvent.click(await screen.findByRole("tab", { name: new RegExp(m.calibration_hidden()) }))
    expect(await screen.findByText(m.calibration_nothing_hidden())).toBeInTheDocument()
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
})
