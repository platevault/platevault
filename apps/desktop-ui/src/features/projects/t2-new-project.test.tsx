/**
 * New Project (065 PRJ-FR-01/02, journey J20 S2): each rig is listed with
 * its camera kind, so a Mono and an OSC rig can be told apart when ticked.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Equipment } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { NewProjectDialog } from "./new-project-dialog"

const rig = (id: string, name: string, colorKind: Equipment["colorKind"]): Equipment => ({
  id,
  name,
  camera: null,
  telescope: null,
  focalLengthMm: null,
  pixelSizeUm: null,
  sensorWidthPx: null,
  sensorHeightPx: null,
  colorKind,
  decisionRevision: 1,
  state: "confirmed",
  provenance: { source: "user" },
})

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

function renderDialog(rigs: Equipment[]) {
  mockIPC((command) => {
    if (command === "library_list_equipment") return rigs
    if (command === "goal_template_list") return []
    if (command === "lookup_provider_get") return { settings: { online: false, provider: "sesame" }, revision: 0 }
    return null
  })
  const root = createRootRoute()
  const router = createRouter({
    routeTree: root.addChildren([createRoute({ getParentRoute: () => root, path: "/", component: () => <NewProjectDialog open onOpenChange={() => undefined} /> })]),
    history: createMemoryHistory({ initialEntries: ["/"] }),
  })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

describe("New Project rig list", () => {
  it("names each rig with its camera kind", async () => {
    renderDialog([rig("rig-esprit", "Esprit", "osc"), rig("rig-redcat", "RedCat", "mono")])
    expect(await screen.findByRole("checkbox", { name: `RedCat · ${m.equipment_mono()}` })).toBeInTheDocument()
    expect(screen.getByRole("checkbox", { name: `Esprit · ${m.equipment_osc()}` })).toBeInTheDocument()
  })

  it("shows a rig with no camera kind by its name alone", async () => {
    renderDialog([rig("rig-plain", "Plain", null)])
    expect(await screen.findByRole("checkbox", { name: "Plain" })).toBeInTheDocument()
  })
})
