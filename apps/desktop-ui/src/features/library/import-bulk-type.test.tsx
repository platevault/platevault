/**
 * Import review's Files table: selecting files replaces the toolbar with a
 * batch bar whose Type as sets one type on every selected file (063 FR-026).
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ImportItem, ImportOperation_Serialize, ImportSession_Serialize, NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { importRoute } from "@/routes"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

const session = (first: number, items: number[], framing: number | null, object: string): ImportSession_Serialize => ({
  key: `k-${first}` as ImportSession_Serialize["key"],
  items,
  framing,
  merged: false,
  object,
  filter: "Ha",
  exposureSeconds: 300,
  night: null,
  target: null,
  targetChosen: false,
  recommended: null,
})

const TWO = [session(1, [1, 2], 1, "M42"), session(3, [3, 4], 2, "M42")]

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
    destinations: [],
    summary: { ready: 4, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0 },
    sessions: TWO,
    splitLimits: { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 },
    splitOverridden: false,
    createdAt: "2026-10-29T10:00:00Z",
    updatedAt: "2026-10-29T10:00:00Z",
    settledAt: null,
    ...over,
  }
}

function renderReview() {
  const root = createRootRoute({
    component: () => (
      <>
        <Outlet />
        <ImportSheet />
      </>
    ),
  })
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/behind", component: () => <h1>behind</h1> }), importRoute(root, () => behind())])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: ["/behind", "/import?import=imp-1&step=review"], initialIndex: 1 }) })
  function behind(): AnyRouter["state"]["resolvedLocation"] {
    return router.state.resolvedLocation
  }
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return userEvent.setup()
}

const item = (seq: number, name: string): ImportItem => ({
  seq,
  sourcePath: encode(`/Volumes/Card-1/${name}`),
  relativePath: encode(name),
  sizeBytes: 1000,
  sha256: null,
  imageType: "LIGHT",
  classification: "light",
  userType: null,
  excluded: false,
  role: null,
  destinationLocationId: null,
  destinationPath: null,
  fallbacks: [],
  rig: null,
  unknownFilter: null,
  phase: "ready",
  duplicate: null,
  block: null,
  reason: null,
  landed: false,
  indexed: false,
})

const ITEMS = [item(1, "a.fits"), item(2, "b.fits"), item(3, "c.fits")]

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Import review bulk Type as (063 FR-026)", () => {
  it("types every selected file, each write at the revision the last one returned", async () => {
    const sets: unknown[] = []
    let revision = 3
    mockIPC((command, args) => {
      if (command === "import_status") return importOp({ revision, sessions: [], items: ITEMS })
      if (command === "import_set_type") {
        sets.push(args)
        revision += 1
        return importOp({ revision, sessions: [], items: ITEMS })
      }
      return null
    })
    const user = renderReview()
    const table = await screen.findByRole("table", { name: m.import_column_files() })
    await user.click(within(table).getByRole("checkbox", { name: "Select a.fits" }))
    await user.click(within(table).getByRole("checkbox", { name: "Select c.fits" }))
    await user.click(await screen.findByRole("button", { name: "More" }))
    await user.click(await screen.findByRole("menuitem", { name: "Type as" }))
    fireEvent.click(await screen.findByRole("menuitem", { name: "Dark" }))
    await waitFor(() => expect(sets).toHaveLength(2))
    expect(sets).toEqual([
      { id: "imp-1", expectedRevision: 3, seq: 1, frameType: "dark" },
      { id: "imp-1", expectedRevision: 4, seq: 3, frameType: "dark" },
    ])
  })
})
