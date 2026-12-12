/**
 * Import review's camera question (LIB-FR-26, LIB-AC-28): a Ready dark or bias
 * whose header model matches several cameras is answered in the review, then
 * Start succeeds.
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ImportItem, ImportOperation_Serialize, NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { importRoute } from "@/routes"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })


const cameras = [
  { cameraId: "cam-a", name: "Cam A" },
  { cameraId: "cam-b", name: "Cam B" },
]
const dark = (seq: number, chosen: string | null) =>
  ({ seq, relativePath: encode(`darks/dark-${seq}.fits`), classification: "dark", userType: null, sizeBytes: 10, excluded: false, phase: "ready", camera: { model: "ASI294", choices: cameras, chosen }, omitted: [], fallbacks: [] }) as unknown as ImportItem

function importOp(revision: number, chosen: string | null): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: null,
    state: "previewed",
    revision,
    items: [dark(1, chosen), dark(2, chosen)],
    destinations: [],
    summary: { ready: 2, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0 },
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


const refused = { code: "invalid_input", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: "cameraChoice" }

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Import review camera question (LIB-FR-26)", () => {
  it("names the unanswered files, takes one camera for both and then starts", async () => {
    let chosen: string | null = null
    const calls: { command: string; args: unknown }[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp(chosen ? 4 : 3, chosen)
      calls.push({ command, args })
      if (command === "import_choose_camera") {
        chosen = (args as { cameraId: string }).cameraId
        return importOp(4, chosen)
      }
      if (command === "import_start") {
        if (!chosen) throw refused
        return importOp(5, chosen)
      }
      return null
    })
    const user = renderReview()
    expect(await screen.findByText("dark-1.fits, dark-2.fits")).toBeInTheDocument()
    expect(screen.getAllByText(m.import_camera_needed())).toHaveLength(2)
    await user.click(await screen.findByRole("checkbox", { name: m.table_select_row({ name: "dark-1.fits" }) }))
    await user.click(await screen.findByRole("checkbox", { name: m.table_select_row({ name: "dark-2.fits" }) }))
    await user.click(await screen.findByRole("button", { name: m.import_use_camera({ name: "Cam B" }) }))
    await waitFor(() => expect(screen.queryByText(m.import_camera_needed_title())).not.toBeInTheDocument())
    expect(calls.find((c) => c.command === "import_choose_camera")?.args).toEqual({ id: "imp-1", expectedRevision: 3, seqs: [1, 2], cameraId: "cam-b" })
    expect(screen.getAllByText("Cam B").length).toBeGreaterThanOrEqual(2)
    await user.click(await screen.findByRole("button", { name: m.import_import_frames({ count: 2, frames: "2" }) }))
    await user.click(await screen.findByRole("button", { name: m.import_copy() }))
    await waitFor(() => expect(calls.some((c) => c.command === "import_start")).toBe(true))
  })
})
