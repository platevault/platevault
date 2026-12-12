/**
 * Calibration › master detail (J11 S6): a mis-assigned master is replaced
 * from the right master's page by assigning it to the session.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [], display })
const master = (id: string, name: string, kind: string) => ({
  input: { form: "master", masterId: id, revision: 2 },
  kind,
  form: "master",
  group: { kind, camera: "ASI2600MM", gain: null, offset: null, channel: null, dimensions: null, binning: null },
  evidence: { values: {}, confirmedEquipment: null },
  missing: [],
  state: { availability: "available", members: 1, availableMembers: 1, excludedMembers: 0, superseded: false },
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

function open(calls: Record<string, unknown>[]) {
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "calibration_list_inputs") return [master("m-old", "old-dark.fits", "dark"), master("m-new", "right-dark.fits", "dark")]
    if (command === "library_list_sessions") return [summary]
    if (command === "pix_session_intake") return { calibration: { sessionId: SESSION, generation: 7, matchingPending: false, dark: pinned("m-old"), flat: { state: "unresolved" }, bias: { state: "unresolved" } } }
    if (command === "calibration_reassign") {
      calls.push(fields)
      return {}
    }
    return null
  })
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch("/calibration") })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: ["/calibration?master=m-new"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

describe("Calibration masters", () => {
  it("opens the right master's detail and assigns it over the session's current master", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls)
    const panel = await screen.findByRole("complementary", { name: "right-dark.fits" })
    // The session carries the old master for the dark kind.
    const row = await within(panel).findByRole("row", { name: /OIII/ })
    await waitFor(() => expect(within(row).getByText("old-dark.fits")).toBeInTheDocument())
    await userEvent.click(within(row).getByRole("button", { name: "Assign" }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]).toMatchObject({ sessionId: SESSION, kind: "dark", input: { form: "master", masterId: "m-new", revision: 2 }, expectedGeneration: 7 })
  })
})
