/**
 * Session actions (astro_plan-zzsrq; 064 LIB-FR-17, LIB-FR-28; 065 PRJ-FR-01,
 * PRJ-FR-08; J37 S4, S7): Edit… and Confirm rig on a Sessions row, Create
 * Project on the session detail and in Add to Project's no-open-Project
 * state, and the New Project sheet opening with the session's Target and rig.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { LibrarySession_Serialize, SessionAdmission_Serialize, SessionSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import type { SessionReviewProps } from "@/app/shell-contract"
import { m } from "@/lib/i18n"
import { routeSearch, stringifySearch } from "@/lib/route-contract"
import { withBrowse } from "@/test/browse-host"
import { AddToProjectDialog } from "./add-to-project"
import { SessionPage } from "./session-page"
import { SessionsPage } from "./sessions-page"

const SESSION_ID = "11111111-1111-1111-1111-111111111111"
const KEY = "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300"
const RIG = { equipmentId: "rig-redcat", name: "RedCat 51" }

const summary = (over: Partial<SessionSummary> = {}): SessionSummary =>
  ({
    session: { id: SESSION_ID, key: KEY, groupingRevision: 4, decisionRevision: 7, assetIds: ["a1"], provisional: [], dateBasis: "date-loc-noon", name: null, notes: null },
    locationIds: [],
    assetCount: 1,
    captureCount: 1,
    availability: "available",
    lastObservedAt: null,
    provisional: false,
    successors: [],
    rig: null,
    ...over,
  }) as SessionSummary

/** The session read: NGC 7000 confirmed as its Target. */
function sessionRead(over: Partial<SessionSummary> = {}): LibrarySession_Serialize {
  const candidate = { id: "t-ngc7000", designation: "NGC 7000", aliases: [], commonName: null, objectType: "HII", coordinates: null, provenance: { source: "user" as const }, providerId: null }
  return {
    detail: {
      summary: summary(over),
      assets: [],
      members: [],
      associations: [{ kind: "target", state: "confirmed", subjectId: "t-ngc7000", provenance: { source: "user" } }],
      lineage: [],
    },
    targetAssessments: [{ candidate, state: "confirmed", evidence: [], provenance: { source: "user" } }],
  } as unknown as LibrarySession_Serialize
}

function admission(rigId: string | null): SessionAdmission_Serialize {
  const unresolved = { state: "unresolved" } as const
  return {
    intake: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 1, superseded: false, targetConfirmed: true, rigId, reviewFinished: false, unreviewedFrames: 3, changedFrames: 0 },
    calibration: { sessionId: SESSION_ID, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
    health: { bias: "intact", dark: "intact", flat: "intact" },
    offline: [],
    blockers: [],
  } as SessionAdmission_Serialize
}

function StandInReview({ sessionId }: SessionReviewProps) {
  return <p>review of {sessionId}</p>
}

function host(answer: (command: string, args: Record<string, unknown>) => unknown) {
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    return withBrowse((c, a) => answer(c, (a ?? {}) as Record<string, unknown>))(command, fields) as never
  })
}

function renderAt(path: string, ui: { dialog?: () => React.ReactNode } = {}) {
  const root = createRootRoute({ component: () => <Outlet /> })
  const tree = root.addChildren([
    createRoute({ getParentRoute: () => root, path: "/sessions", component: () => <SessionsPage newProject={() => null} />, validateSearch: routeSearch("/sessions") }),
    createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId", component: () => <SessionPage review={StandInReview} />, validateSearch: routeSearch("/sessions/$sessionId") }),
    createRoute({ getParentRoute: () => root, path: "/projects", component: () => <p>projects</p>, validateSearch: routeSearch("/projects") }),
    createRoute({ getParentRoute: () => root, path: "/dialog", component: () => <>{ui.dialog?.()}</>, validateSearch: routeSearch("/projects") }),
  ])
  const router = createRouter({ routeTree: tree, stringifySearch, history: createMemoryHistory({ initialEntries: [path] }) })
  const client = createQueryClient()
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { router, client, user: userEvent.setup() }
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

const rowMenu = async (user: ReturnType<typeof userEvent.setup>) => user.click(await screen.findByRole("button", { name: /^Actions for/ }))

describe("Sessions row actions (LIB-FR-28, LIB-FR-17)", () => {
  const sessionsHost = (row: SessionSummary, onUpdate?: (args: Record<string, unknown>) => unknown) =>
    host((command, args) => {
      if (command === "library_list_sessions") return [row]
      if (command === "library_session") return sessionRead(row)
      if (command === "library_session_update") return onUpdate?.(args) ?? row.session
      if (command === "library_list_locations" || command === "library_list_operations") return []
      return null
    })

  it("offers Edit… on a row and saves the name and notes through the Edit dialog", async () => {
    const saved: Record<string, unknown>[] = []
    sessionsHost(summary(), (args) => void saved.push(args))
    const { user } = renderAt("/sessions")
    await rowMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_edit()}`) }))
    const dialog = await screen.findByRole("dialog")
    await user.type(await within(dialog).findByRole("textbox", { name: m.newproject_field_name() }), "Wide field")
    await user.type(within(dialog).getByRole("textbox", { name: m.newproject_notes() }), "Dew")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(saved).toEqual([{ sessionId: SESSION_ID, expectedDecisionRevision: 7, name: "Wide field", notes: "Dew" }]))
  })

  it("offers no Edit… and no Confirm rig on a Trashed row", async () => {
    sessionsHost(summary({ availability: "trashed" }))
    const { user } = renderAt("/sessions?filter=trashed")
    await rowMenu(user)
    await screen.findByRole("menuitem", { name: m.session_details() })
    expect(screen.queryByRole("menuitem", { name: new RegExp(`^${m.session_edit()}`) })).toBeNull()
    expect(screen.queryByRole("menuitem", { name: m.session_confirm_rig() })).toBeNull()
  })

  it("offers Confirm rig on a row whose rig is unsettled and opens the Rig step", async () => {
    sessionsHost(summary())
    const { user, router } = renderAt("/sessions")
    await rowMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: m.session_confirm_rig() }))
    await waitFor(() => expect(router.state.location.pathname).toBe(`/sessions/${SESSION_ID}`))
    expect(router.state.location.search).toEqual({ step: "rig" })
  })

  it("offers no Confirm rig on a row with a confirmed rig", async () => {
    sessionsHost(summary({ rig: RIG }))
    const { user } = renderAt("/sessions")
    await rowMenu(user)
    await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_edit()}`) })
    expect(screen.queryByRole("menuitem", { name: m.session_confirm_rig() })).toBeNull()
  })
})

describe("Create Project from a session (PRJ-FR-08)", () => {
  it("opens New Project with the session's Target and rig from the session detail, and adds no session", async () => {
    const writes: string[] = []
    host((command) => {
      if (command === "library_session") return sessionRead()
      if (command === "pix_session_intake") return admission("rig-redcat")
      if (command === "project_add_sessions" || command === "project_create") writes.push(command)
      return null
    })
    const { user, router } = renderAt(`/sessions/${SESSION_ID}`)
    await user.click(await screen.findByRole("button", { name: m.session_label() }))
    const item = await screen.findByRole("menuitem", { name: new RegExp(`^${m.newproject_create()}`) })
    expect(item).toHaveAccessibleDescription(m.session_create_project_hint())
    await user.click(item)
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects"))
    expect(router.state.location.search).toEqual({ new: "open", target: "t-ngc7000", targetName: "NGC 7000", rig: "rig-redcat" })
    expect(writes).toEqual([])
  })

  it("Create Project in the no-open-Project state of Add to Project opens New Project with the Target and rig", async () => {
    host((command) => {
      if (command === "project_list") return []
      if (command === "pix_session_intake") return admission("rig-redcat")
      return null
    })
    const session = { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }
    const { user, router } = renderAt("/dialog", {
      dialog: () => <AddToProjectDialog session={session} target={{ id: "t-ngc7000", designation: "NGC 7000" }} sessionName="Wide field" open onOpenChange={() => undefined} />,
    })
    await screen.findByText(m.target_no_open_project())
    const create = screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) })
    await waitFor(() => expect(create).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(create)
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects"))
    expect(router.state.location.search).toEqual({ new: "open", target: "t-ngc7000", targetName: "NGC 7000", rig: "rig-redcat" })
  })

  it("keeps Create Project unavailable and shows Retry when a refetch of the association read fails over cached data", async () => {
    let failing = false
    host((command) => {
      if (command === "project_list") return []
      if (command === "pix_session_intake") {
        if (failing) throw { code: "persistence_failure", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
        return admission("rig-redcat")
      }
      return null
    })
    const session = { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }
    const { user, router, client } = renderAt("/dialog", {
      dialog: () => <AddToProjectDialog session={session} target={{ id: "t-ngc7000", designation: "NGC 7000" }} sessionName="Wide field" open onOpenChange={() => undefined} />,
    })
    const create = () => screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) })
    await waitFor(() => expect(create()).not.toHaveAttribute("aria-disabled", "true"))
    failing = true
    await act(() => client.refetchQueries({ queryKey: ["library"] }))
    const retry = await screen.findByRole("button", { name: m.verb_retry() })
    expect(create()).toHaveAttribute("aria-disabled", "true")
    await user.click(create())
    expect(router.state.location.pathname).toBe("/dialog")
    failing = false
    await user.click(retry)
    await waitFor(() => expect(create()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(create())
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects"))
    expect(router.state.location.search).toEqual({ new: "open", target: "t-ngc7000", targetName: "NGC 7000", rig: "rig-redcat" })
  })

  it("keeps Create Project unavailable when the association read fails, shows the error with Retry, and opens the sheet once the read succeeds", async () => {
    let failing = true
    host((command) => {
      if (command === "project_list") return []
      if (command === "pix_session_intake") {
        if (failing) throw { code: "persistence_failure", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
        return admission(null)
      }
      return null
    })
    const session = { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }
    const { user, router } = renderAt("/dialog", {
      dialog: () => <AddToProjectDialog session={session} target={{ id: "t-ngc7000", designation: "NGC 7000" }} sessionName="Wide field" open onOpenChange={() => undefined} />,
    })
    const retry = await screen.findByRole("button", { name: m.verb_retry() })
    const create = screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) })
    expect(create).toHaveAttribute("aria-disabled", "true")
    await user.click(create)
    expect(router.state.location.pathname).toBe("/dialog")
    failing = false
    await user.click(retry)
    await waitFor(() => expect(screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) })).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects"))
    expect(router.state.location.search).toEqual({ new: "open", target: "t-ngc7000", targetName: "NGC 7000" })
  })

  it("keeps Create Project unavailable on a row whose session read fails", async () => {
    host((command) => {
      if (command === "project_list") return []
      if (command === "pix_session_intake") return admission(null)
      if (command === "library_session") throw { code: "persistence_failure", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
      return null
    })
    const session = { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }
    const { user, router } = renderAt("/dialog", {
      dialog: () => <AddToProjectDialog session={session} target={null} sessionName="Wide field" open onOpenChange={() => undefined} />,
    })
    await screen.findByRole("button", { name: m.verb_retry() })
    const create = screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) })
    expect(create).toHaveAttribute("aria-disabled", "true")
    await user.click(create)
    expect(router.state.location.pathname).toBe("/dialog")
  })

  it("opens the sheet when a successful read has no Target or rig", async () => {
    host((command) => {
      if (command === "project_list") return []
      if (command === "pix_session_intake") return admission(null)
      return null
    })
    const session = { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 7 }
    const { user, router } = renderAt("/dialog", {
      dialog: () => <AddToProjectDialog session={session} target={{ id: "t-ngc7000", designation: "NGC 7000" }} sessionName="Wide field" open onOpenChange={() => undefined} />,
    })
    await screen.findByText(m.target_no_open_project())
    const create = screen.getByRole("button", { name: new RegExp(`^${m.newproject_create()}`) })
    await waitFor(() => expect(create).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(create)
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects"))
  })
})
