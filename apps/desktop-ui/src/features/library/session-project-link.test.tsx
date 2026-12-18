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
  intake: { sessionId: LIGHTS, groupingRevision: 4, decisionRevision: 1, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 },
  calibration: { sessionId: LIGHTS, generation: 1, matchingPending: false, dark: { state: "unresolved" }, flat: { state: "unresolved" }, bias: { state: "unresolved" } },
  health: { dark: "intact", flat: "intact", bias: "intact" },
  blockers: [],
} as unknown as SessionAdmission_Serialize

function renderSession(holders: { id: string; name: string }[]) {
  const calls: string[] = []
  mockIPC((command) => {
    calls.push(command)
    if (command === "library_session") return session
    if (command === "pix_session_intake") return admission
    if (command === "project_holding_session") return holders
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
  return calls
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
  it("links to every Project that holds the session, from one read", async () => {
    const calls = renderSession([
      { id: "p1", name: "Cygnus HOO" },
      { id: "p1001", name: "Zeta last" },
    ])
    expect(await screen.findByRole("link", { name: "Cygnus HOO" })).toHaveAttribute("href", "/projects/p1")
    expect(await screen.findByRole("link", { name: "Zeta last" })).toHaveAttribute("href", "/projects/p1001")
    expect(screen.getByText(m.project_noun(), { selector: "dt" })).toBeInTheDocument()
    expect(calls.filter((c) => c === "project_holding_session")).toHaveLength(1)
    expect(calls.filter((c) => c === "project_list" || c === "project_inputs")).toEqual([])
  })

  it("shows no Project row when no Project holds the session", async () => {
    const calls = renderSession([])
    await screen.findByText(m.session_intake())
    await new Promise((r) => setTimeout(r, 50))
    expect(screen.queryByText(m.project_noun(), { selector: "dt" })).toBeNull()
    expect(calls.filter((c) => c === "project_holding_session")).toHaveLength(1)
  })
})
