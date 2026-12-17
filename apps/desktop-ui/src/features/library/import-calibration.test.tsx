/**
 * STO-IMP-FR-02: a missing Calibration location blocks the calibration items;
 * Import review offers Add Calibration location, which registers the picked
 * folder with the calibration role and rechecks the preview.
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

const dark = (over: Partial<ImportItem>): ImportItem =>
  ({
    seq: 1,
    sourcePath: encode("/Volumes/Card-1/dark.fits"),
    relativePath: encode("dark.fits"),
    sizeBytes: 10,
    sha256: null,
    imageType: "Dark",
    classification: "dark",
    userType: null,
    excluded: false,
    role: "calibration",
    destinationLocationId: null,
    destinationPath: null,
    fallbacks: [],
    rig: null,
    unknownFilter: null,
    phase: "blocked",
    duplicate: null,
    block: { kind: "missing_role", role: "calibration" },
    reason: null,
    landed: false,
    indexed: false,
    ...over,
  }) as ImportItem

function importOp(items: ImportItem[]): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: null,
    state: "previewed",
    revision: 3,
    items,
    destinations: [],
    summary: { ready: 0, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: items.length, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesLeft: 0 },
    sessions: [],
    splitLimits: { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 },
    splitOverridden: false,
    createdAt: "2026-10-29T10:00:00Z",
    updatedAt: "2026-10-29T10:00:00Z",
    settledAt: null,
  } as unknown as ImportOperation_Serialize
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

describe("Import review missing Calibration location (STO-IMP-FR-02)", () => {
  it("registers the picked folder as Calibration and rechecks", async () => {
    let registered = false
    const calls: { command: string; args: unknown }[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp([dark({ phase: registered ? "ready" : "blocked", block: registered ? null : { kind: "missing_role", role: "calibration" } })])
      // The dialog's event listeners are not library commands.
      if (command.startsWith("plugin:event|")) return command === "plugin:event|listen" ? (args as { handler: number }).handler : null
      calls.push({ command, args })
      if (command === "library_pick_folder") return encode("/data/Calibration")
      if (command === "library_register_location") {
        registered = true
        return { id: "loc-cal" }
      }
      if (command === "import_recheck") return importOp([])
      return null
    })
    const user = renderReview()
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.location_role_calibration_add()}`) }))
    await waitFor(() => expect(calls.map((c) => c.command)).toEqual(["library_pick_folder", "library_register_location", "import_recheck"]))
    expect(calls[1]?.args).toEqual({ path: encode("/data/Calibration"), displayName: "Calibration", role: "calibration" })
    expect(calls[2]?.args).toEqual({ id: "imp-1", expectedRevision: 3 })
    await waitFor(() => expect(screen.queryByRole("button", { name: new RegExp(`^${m.location_role_calibration_add()}`) })).not.toBeInTheDocument())
  })

  it("offers nothing when no item lacks a Calibration location", async () => {
    mockIPC((command) => (command === "import_status" ? importOp([dark({ block: { kind: "missing_role", role: "captures" } })]) : null))
    renderReview()
    await screen.findAllByText(m.import_destinations())
    expect(screen.queryByRole("button", { name: new RegExp(`^${m.location_role_calibration_add()}`) })).not.toBeInTheDocument()
  })
})
