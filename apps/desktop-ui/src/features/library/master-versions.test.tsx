/**
 * Calibration › master detail › Versions (CAL-FR-14, CAL-AC-16): a master lists
 * its dated versions with the SHA-256 and where each came from, in the order
 * the library gives, with no Latest mark.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, within } from "@testing-library/react"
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
const version = (id: string, name: string, origin: unknown, observed: Record<string, unknown>, sha: string) => ({
  id,
  revision: 1,
  kind: "dark",
  locationId: "l",
  relativePath: path(name),
  observed,
  provenance: { reviewId: "r", source: { relativePath: path(name), sha256: sha, fingerprint: {} }, origin, adoptedAt: "2026-10-02T10:00:00Z" },
  hidden: false,
  versionOf: id === "v1" ? null : "v1",
})
const SHA1 = "a1".repeat(32)
const SHA2 = "b2".repeat(32)
const SHA3 = "c3".repeat(32)
const three = () => [
  version("v1", "dark-may.fits", { kind: "location", locationId: "l", locationName: "Cal", relativePath: path("dark-may.fits") }, { dateLocal: "2026-05-04", dateObs: "2026-05-05T01:00:00Z" }, SHA1),
  version("v2", "dark-sep.fits", { kind: "processing", projectId: "p", projectName: "M31 LRGB", offerId: "o", relativePath: path("m.fits") }, { dateLocal: null, dateObs: "2026-09-10T22:30:00Z" }, SHA2),
  version("v3", "dark-undated.fits", { kind: "import", folder: path("/Users/me/masters"), relativePath: path("d.fits") }, { dateLocal: null, dateObs: null }, SHA3),
]
const failure = { code: "persistence_failure", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }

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

function open(versions: () => unknown) {
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    const page = (rows: unknown[]) => rows.slice(fields.offset as number, (fields.offset as number) + (fields.limit as number))
    if (command === "calibration_list_inputs") return page([MASTER])
    if (command === "library_list_sessions") return page([])
    if (command === "calibration_master_use") return { projects: [], sessions: [] }
    if (command === "calibration_master_versions") return versions()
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

const table = async () => within(await screen.findByRole("complementary", { name: "dark-300.fits" })).findByRole("table", { name: m.calibration_versions() })

describe("Calibration › master versions", () => {
  it("lists each version with its capture day, SHA-256 and origin, in the order the library gives, with no Latest mark", async () => {
    open(three)
    const rows = within(await table()).getAllByRole("row").slice(1)
    expect(rows).toHaveLength(3)
    expect(within(rows[0]!).getByText("4 May 2026")).toBeInTheDocument()
    expect(within(rows[0]!).getByText(SHA1)).toBeInTheDocument()
    expect(within(rows[1]!).getByText(SHA2)).toBeInTheDocument()
    expect(within(rows[2]!).getByText(SHA3)).toBeInTheDocument()
    expect(screen.queryByText(/latest/i)).not.toBeInTheDocument()
  })

  it("reads a capture day as the calendar day written, and a version without one as a dash", async () => {
    open(three)
    const rows = within(await table()).getAllByRole("row").slice(1)
    // dateLocal wins over the UTC instant, which falls on the next day.
    expect(within(rows[0]!).queryByText("5 May 2026")).not.toBeInTheDocument()
    expect(within(rows[1]!).getByText("10 Sep 2026")).toBeInTheDocument()
    expect(within(rows[2]!).getAllByText("–").length).toBeGreaterThanOrEqual(1)
  })

  it("words each origin: scanned in a location, generated in a Project's Processing, imported from a folder", async () => {
    open(three)
    const rows = within(await table()).getAllByRole("row").slice(1)
    expect(within(rows[0]!).getByText(`${m.calibration_origin_indexed()} · Cal`)).toBeInTheDocument()
    expect(within(rows[1]!).getByText(`${m.calibration_origin_generated()} · M31 LRGB`)).toBeInTheDocument()
    expect(within(rows[2]!).getByText(`${m.calibration_origin_imported()} · /Users/me/masters`)).toBeInTheDocument()
  })

  it("says No versions recorded when the library lists none", async () => {
    open(() => [])
    expect(await screen.findByText(m.calibration_versions_empty())).toBeInTheDocument()
  })

  it("shows a failed read as an error with Retry, and reads again on Retry", async () => {
    let reads = 0
    open(() => (reads++ === 0 ? Promise.reject(failure) : three()))
    const retry = await screen.findByRole("button", { name: m.verb_retry() })
    await userEvent.click(retry)
    expect(await screen.findByText(SHA1)).toBeInTheDocument()
    expect(reads).toBe(2)
  })
})
