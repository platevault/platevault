/**
 * The session page's Project row (J04 S5): a session an attached Project holds
 * links to it; a session no Project holds shows no row. Against a mocked library host.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { LibrarySession_Serialize, SessionAdmission_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { SessionPage } from "./session-page"

const LIGHTS = "11111111-1111-1111-1111-111111111111"

const session = {
  detail: {
    summary: { session: { id: LIGHTS, key: "capture-v1|type=light|night=2026-09-12@date-loc-noon", groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }, locationIds: [], assetCount: 0, captureCount: 0, availability: "available", successors: [] },
    assets: [],
    members: [],
    associations: [],
    lineage: [],
  },
  targetAssessments: [],
} as unknown as LibrarySession_Serialize

const admission = {
  intake: { sessionId: LIGHTS, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 },
  calibration: { sessionId: LIGHTS, generation: 1, matchingPending: false, dark: { state: "unresolved" }, flat: { state: "unresolved" }, bias: { state: "unresolved" } },
  health: { dark: "intact", flat: "intact", bias: "intact" },
  blockers: [],
} as unknown as SessionAdmission_Serialize

const project = (id: string, name: string) => ({ id, name, lifecycle: "open", revision: 1, subjects: [], rigCount: 0, goalCount: 0 })

function renderSession(holders: string[]) {
  mockIPC((command, args) => {
    if (command === "library_session") return session
    if (command === "pix_session_intake") return admission
    if (command === "project_list") return [project("p1", "Cygnus HOO"), project("p2", "Other")]
    if (command === "project_inputs") {
      const id = (args as { projectId: string }).projectId
      return { desired: { sessions: holders.includes(id) ? [{ sessionId: LIGHTS }] : [] } }
    }
    return null
  })
  const root = createRootRoute()
  const tree = root.addChildren([
    createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId", component: () => <SessionPage review={() => null} /> }),
    createRoute({ getParentRoute: () => root, path: "/projects/$projectId", component: () => null }),
  ])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: [`/sessions/${LIGHTS}`] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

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

describe("Session › Project link (J04 S5)", () => {
  it("links to the Project that holds the session", async () => {
    renderSession(["p1"])
    const link = await screen.findByRole("link", { name: "Cygnus HOO" })
    expect(link).toHaveAttribute("href", "/projects/p1")
    expect(screen.getByText(m.project_noun(), { selector: "dt" })).toBeInTheDocument()
    expect(screen.queryByRole("link", { name: "Other" })).toBeNull()
  })

  it("shows no Project row when no Project holds the session", async () => {
    renderSession([])
    await screen.findByText(m.session_intake())
    await new Promise((r) => setTimeout(r, 50))
    expect(screen.queryByText(m.project_noun(), { selector: "dt" })).toBeNull()
    expect(screen.queryByRole("link", { name: "Cygnus HOO" })).toBeNull()
  })
})
