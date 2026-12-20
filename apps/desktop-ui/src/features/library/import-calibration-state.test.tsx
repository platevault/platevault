/**
 * Import review's calibration state per new light session and its unknown
 * FILTER prompt (STO-IMP-FR-03, STO-IMP-AC-11): darks, flats and bias read as
 * pinned, suggested or not found; a kind is answered with No or Leave for
 * later, and an unknown FILTER offers "Add {value} to {rig}" without holding
 * the import back.
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ImportItem_Serialize, ImportKindReview_Serialize, ImportOperation_Serialize, NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { importRoute } from "@/routes"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

afterEach(() => {
  cleanup()
  clearMocks()
})

const light = { seq: 1, relativePath: encode("lights/ha-1.fits"), classification: "light", userType: null, sizeBytes: 10, excluded: false, phase: "ready", camera: null, omitted: [], fallbacks: [], unknownFilter: { equipmentId: "rig-1", rigName: "Main rig", value: "Halpha7" } } as unknown as ImportItem_Serialize

const input = { inputId: "in-1", items: [], captured: null, revision: null }
const calibration = (flat: ImportKindReview_Serialize["choice"]): ImportKindReview_Serialize[] => [
  { kind: "dark", state: { state: "pinned", input }, choice: null },
  { kind: "bias", state: { state: "suggested", input, cautions: [] }, choice: null },
  { kind: "flat", state: { state: "not_found" }, choice: flat },
]

function importOp(revision: number, flat: ImportKindReview_Serialize["choice"]): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: null,
    state: "previewed",
    revision,
    items: [light],
    destinations: [],
    receiving: [],
    summary: { ready: 1, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0 },
    sessions: [
      { key: "k", items: [1], framing: null, merged: false, object: "M31", filter: "Halpha7", exposureSeconds: 300, night: "2026-10-12", target: null, targetChosen: false, recommended: null, calibration: calibration(flat) },
    ] as unknown as ImportOperation_Serialize["sessions"],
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
  const tree = root.addChildren([
    createRoute({ getParentRoute: () => root, path: "/behind", component: () => <h1>behind</h1> }),
    createRoute({ getParentRoute: () => root, path: "/settings/equipment", component: () => <h1>equipment page</h1> }),
    importRoute(root, () => behind()),
  ])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: ["/behind", "/import?import=imp-1"], initialIndex: 1 }) })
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

describe("Import review calibration state (STO-IMP-AC-11)", () => {
  it("shows darks pinned, bias suggested and flats not found, and leaves the flats for later", async () => {
    let flat: ImportKindReview_Serialize["choice"] = null
    const calls: { command: string; args: unknown }[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp(flat ? 4 : 3, flat)
      calls.push({ command, args })
      if (command === "import_choose_calibration") {
        flat = (args as { choice: ImportKindReview_Serialize["choice"] }).choice
        return importOp(4, flat)
      }
      return null
    })
    const user = renderReview()
    expect(await screen.findByText(new RegExp(`${m.calibration_kind_dark()}: ${m.calibration_choice_pinned_auto()}`))).toBeInTheDocument()
    expect(screen.getByText(new RegExp(`${m.calibration_kind_bias()}: ${m.calibration_choice_suggested()}`))).toBeInTheDocument()
    expect(screen.getByText(new RegExp(`${m.calibration_kind_flat()}: ${m.status_not_found()}`))).toBeInTheDocument()

    const sessions = await screen.findByRole("table", { name: m.import_review_sessions() })
    await user.click(within(sessions).getByRole("button", { name: m.actions_for({ name: "M31 · Halpha7 · 300 s · 12 Oct" }) }))
    await user.click(await screen.findByRole("menuitem", { name: m.import_calibration_later({ kind: m.calibration_kind_flat() }) }))
    await waitFor(() => expect(calls.find((c) => c.command === "import_choose_calibration")?.args).toEqual({ id: "imp-1", expectedRevision: 3, seq: 1, kind: "flat", choice: "later", shown: null }))
    expect(await screen.findByText(new RegExp(`${m.calibration_kind_flat()}: ${m.calibration_choice_waiting()}`))).toBeInTheDocument()
  })
})

describe("Import review unknown FILTER (STO-IMP-FR-03)", () => {
  it("offers Add {value} to {rig} and leaves Import available", async () => {
    mockIPC((command) => (command === "import_status" ? importOp(3, null) : null))
    const user = renderReview()
    expect(await screen.findByText(m.session_unknown_filter({ value: "Halpha7" }))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.import_import_frames({ count: 1, frames: "1" }) })).toBeEnabled()
    await user.click(screen.getByRole("button", { name: m.equipment_add_value_to_rig({ value: "Halpha7", rig: "Main rig" }) }))
    expect(await screen.findByRole("heading", { name: "equipment page" })).toBeInTheDocument()
  })
})
