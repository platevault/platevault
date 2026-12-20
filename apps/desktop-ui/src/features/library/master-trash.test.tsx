/**
 * Calibration › Move to Trash for a whole master (CAL-FR-17, CAL-AC-20): the
 * review names each version file with its SHA-256 and the sessions that need
 * calibration again; a Project using the master refuses; Confirm writes the
 * reviewed digest.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const MASTER = {
  input: { form: "master", masterId: "m-1", revision: 2 },
  kind: "dark",
  form: "master",
  group: { kind: "dark", camera: "ASI2600MM", gain: null, offset: null, channel: null, dimensions: null, binning: null },
  evidence: { values: {}, confirmedEquipment: null },
  missing: [],
  state: { availability: "available", members: 1, availableMembers: 1, excludedMembers: 0, superseded: false, hidden: false },
  master: { basis: "imagetyp", stackCount: 30, detector: "d" },
  origin: null,
  provenance: { origin: { kind: "location", locationId: "l", locationName: "Cal", relativePath: path("darks/dark-300.fits") } },
  reusable: true,
  locationIds: [],
  memberAssets: [],
  ageDays: null,
  old: false,
  cameraConflict: [],
}
const SHA = "ab12".repeat(16)
const SESSION = "11111111-1111-1111-1111-111111111111"
const session = { session: { id: SESSION, key: "night=2026-10-01|filter=OIII|exposure_s=300", framing: null }, captureCount: 12, availability: "available", provisional: false }
const file = (name: string, support: unknown = { support: "supported" }) => ({ masterId: "m-1", path: path(`/cal/${name}`), identity: { volume: "v", fileId: "1" }, sizeBytes: 1024, sha256: SHA, support })
const review = (over: Record<string, unknown> = {}) => ({ masterId: "m-1", files: [file("dark-300.fits"), file("dark-300-v2.fits")], sessions: [SESSION], digest: "d1", ...over })
const failure = (code: string, masterRefusal: unknown = null) => ({ code, identity: "m-1", scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal, refused: [] })
const used = failure("invalid_input", { reason: "used_by_project", master: "m-1", projects: ["M31 LRGB"] })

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
  /** The review read, by call number from 0; a rejection is returned with `Promise.reject`. */
  review?: (call: number) => unknown
  trash?: () => unknown
}

function open(calls: Record<string, unknown>[], world: World) {
  let reads = 0
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    const page = (rows: unknown[]) => rows.slice(fields.offset as number, (fields.offset as number) + (fields.limit as number))
    if (command === "calibration_list_inputs") return page([MASTER])
    if (command === "library_list_sessions") return page([session])
    if (command === "calibration_master_use") return { projects: [], sessions: [SESSION] }
    if (command === "pix_session_intake") return { calibration: { sessionId: SESSION, generation: 1, matchingPending: false, dark: { state: "unresolved" }, flat: { state: "unresolved" }, bias: { state: "unresolved" } } }
    if (command === "calibration_trash_master_review") return world.review ? world.review(reads++) : review()
    if (command === "calibration_trash_master") {
      calls.push({ command, ...fields })
      return world.trash ? world.trash() : { masterId: "m-1", moved: [path("/cal/dark-300.fits"), path("/cal/dark-300-v2.fits")], remaining: [], releasedSessions: [SESSION] }
    }
    return null
  })
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch("/calibration") })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: ["/calibration?master=m-1"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

const panel = () => screen.findByRole("complementary", { name: "dark-300.fits" })
const trashButton = async () => within(await panel()).findByRole("button", { name: m.common_move_to_trash() })
const off = (button: HTMLElement) => button.hasAttribute("disabled") || button.getAttribute("aria-disabled") === "true"

describe("Calibration › Move to Trash", () => {
  it("reviews every version file with its SHA-256 and names the sessions that need calibration again, writing nothing", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, {})
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(false))
    await userEvent.click(button)
    const dialog = await screen.findByRole("alertdialog")
    expect(within(dialog).getByText(m.calibration_trash_master_files({ count: 2 }), { exact: false })).toBeInTheDocument()
    expect(within(dialog).getByText(/Need calibration again: .*OIII/)).toBeInTheDocument()
    expect(within(dialog).getByText("dark-300-v2.fits")).toBeInTheDocument()
    expect(within(dialog).getAllByText(SHA).length).toBeGreaterThanOrEqual(2)
    expect(calls).toEqual([])
  })

  it("is refused while a Project uses the master, naming the Project, and writes nothing", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { review: () => Promise.reject(used) })
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(true))
    await userEvent.click(button)
    expect(await screen.findByText(m.calibration_trash_master_refused({ projects: "M31 LRGB" }), { exact: false })).toBeInTheDocument()
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
    expect(calls).toEqual([])
  })

  it("writes the reviewed digest on Confirm and leaves the master's page", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, {})
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(false))
    await userEvent.click(button)
    const dialog = await screen.findByRole("alertdialog")
    await userEvent.click(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]).toMatchObject({ masterId: "m-1", digest: "d1" })
    await waitFor(() => expect(screen.queryByRole("complementary", { name: "dark-300.fits" })).not.toBeInTheDocument())
  })

  it("writes nothing on Cancel", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, {})
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(false))
    await userEvent.click(button)
    const dialog = await screen.findByRole("alertdialog")
    await userEvent.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument())
    expect(calls).toEqual([])
  })

  it("does not write a review that moved since the dialog opened", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { review: (call) => (call === 0 ? review() : review({ digest: "d2" })) })
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(false))
    await userEvent.click(button)
    const dialog = await screen.findByRole("alertdialog")
    await userEvent.click(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument()
    expect(calls).toEqual([])
  })

  it("shows the library's reason and keeps the master when it refuses the move", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, { trash: () => Promise.reject(failure("identity_conflict")) })
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(false))
    await userEvent.click(button)
    const dialog = await screen.findByRole("alertdialog")
    await userEvent.click(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))
    expect(await screen.findByRole("alert")).toHaveTextContent(m.action_failure_identity_conflict())
    expect(calls).toHaveLength(1)
    expect(screen.getByRole("complementary", { name: "dark-300.fits" })).toBeInTheDocument()
  })

  it("keeps the master and says what stayed when a file did not move", async () => {
    const calls: Record<string, unknown>[] = []
    const stayed = { masterId: "m-1", path: path("/cal/dark-300-v2.fits"), reason: { code: "trash_failed", detail: "", nowAt: null } }
    open(calls, { trash: () => ({ masterId: "m-1", moved: [path("/cal/dark-300.fits")], remaining: [stayed], releasedSessions: [] }) })
    const button = await trashButton()
    await waitFor(() => expect(off(button)).toBe(false))
    await userEvent.click(button)
    const dialog = await screen.findByRole("alertdialog")
    await userEvent.click(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(await screen.findByText(/1 moved to the Trash, 1 stayed/)).toBeInTheDocument()
    expect(screen.getByRole("complementary", { name: "dark-300.fits" })).toBeInTheDocument()
  })
})
