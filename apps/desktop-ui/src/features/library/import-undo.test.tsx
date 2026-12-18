/** Import review's Leave out and Take back in offer Undo inside the dialog (063 FR-029). */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ImportItem_Serialize, ImportOperation_Serialize, NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { importRoute } from "@/routes"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

const item = (excluded: boolean): ImportItem_Serialize => ({
  seq: 1,
  sourcePath: encode("/Volumes/Card-1/a.fits"),
  relativePath: encode("a.fits"),
  sizeBytes: 10,
  sha256: null,
  imageType: "Light",
  classification: "light",
  userType: null,
  excluded,
  role: null,
  destinationLocationId: null,
  destinationPath: null,
  fallbacks: [],
  rig: null,
  framingLabel: null,
  targetChoice: null,
  targetId: null,
  calibrationChoice: [],
  repinOptIns: [],
  answerRefusals: [],
  cameraChoice: null,
  camera: null,
  omitted: [],
  unknownFilter: null,
  phase: excluded ? "excluded" : "ready",
  duplicate: null,
  block: null,
  reason: null,
  landed: false,
  indexed: false,
})

function importOp(revision: number, excluded: boolean): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: null,
    state: "previewed",
    revision,
    items: [item(excluded)],
    destinations: [],
    receiving: [],
    summary: { ready: 1, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0 },
    sessions: [],
    splitLimits: { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 },
    splitOverridden: false,
    createdAt: "2026-10-29T10:00:00Z",
    updatedAt: "2026-10-29T10:00:00Z",
    settledAt: null,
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

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Import review Undo (063 FR-029)", () => {
  it("offers Undo for Leave out in the open dialog and puts the file back in", async () => {
    let revision = 3
    let excluded = false
    const writes: unknown[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp(revision, excluded)
      if (command === "import_set_excluded") {
        writes.push(args)
        excluded = (args as { excluded: boolean }).excluded
        revision += 1
        return importOp(revision, excluded)
      }
      return null
    })
    const user = renderReview()
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "a.fits" }) }))
    await user.click(await screen.findByRole("menuitem", { name: m.import_leave_out() }))
    expect(await screen.findByText(m.import_left_out_notice({ name: "a.fits" }))).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.wrapup_undo() }))
    await waitFor(() => expect(writes).toHaveLength(2))
    expect(writes[1]).toMatchObject({ excluded: false, expectedRevision: 4 })
    expect(excluded).toBe(false)
    await waitFor(() => expect(screen.queryByText(m.import_left_out_notice({ name: "a.fits" }))).not.toBeInTheDocument())
  })
})
