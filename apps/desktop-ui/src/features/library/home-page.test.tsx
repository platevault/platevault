/**
 * Home's overflow and unread-list guards (J18 S6, S7, S7a): a section that
 * holds more than five rows links to the page with all of them, Status never
 * shows more than five rows between its two lists, and an unread
 * needs-calibration list is never read as a first run.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { HomeDashboard_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { withBrowse } from "@/test/browse-host"
import { HomePage } from "./home-page"
import { SessionsPage } from "./sessions-page"
import { EFFECTIVE, VALUES } from "@/test/plan-criteria"

const loose = (search: Record<string, unknown>) => search as Record<string, string>

function renderHome() {
  const root = createRootRoute()
  const tree = root.addChildren([
    createRoute({ getParentRoute: () => root, path: "/", component: HomePage, validateSearch: loose }),
    createRoute({ getParentRoute: () => root, path: "/sessions", component: () => <SessionsPage newProject={() => null} />, validateSearch: loose }),
    createRoute({ getParentRoute: () => root, path: "/projects/$projectId", component: () => <h1>project page</h1>, validateSearch: loose }),
    createRoute({ getParentRoute: () => root, path: "/activity", component: () => <h1>activity page</h1>, validateSearch: loose }),
  ])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { router, user: userEvent.setup() }
}

const tonight = { site: null, timeZone: null, night: null, criteria: EFFECTIVE, goals: [], nextGoodNight: null, windows: [], moon: null, darkness: null, method: "skymath", unavailableReason: "no_criteria" }

function dashboard(over: Record<string, unknown> = {}): HomeDashboard_Serialize {
  return {
    topLine: { needsTarget: 0, notInAnyProject: 0, needsCalibration: 0 },
    projects: [],
    calibrationProcesses: [],
    newSessions: { needsTarget: [], needsReview: [], notInProject: [], unreviewed: [], readyToAdd: [] },
    tonight,
    runningWork: [],
    ...over,
  } as unknown as HomeDashboard_Serialize
}

const summary = (id: string) => ({
  session: { id, key: `capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300|${id}`, groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: "date-loc-noon" },
  locationIds: [],
  assetCount: 1,
  captureCount: 1,
  availability: "available",
  lastObservedAt: null,
  provisional: false,
  successors: [],
})
const location = (n: number) => ({
  location: { id: `loc-${n}`, name: `Captures ${n}`, path: { encoding: "unix-bytes", payload: [], display: `/c${n}` }, role: "captures", availability: "available", freeBytes: 1 << 30, usedBytes: 0, lowSpace: null, lastObservedAt: null, lifecycle: "active", volumeKind: "local" },
})
const scan = (n: number) => ({ kind: "scan", operationId: `op-${n}` })

function host(answer: (command: string, payload?: unknown) => unknown) {
  mockIPC((command, payload) => {
    if (command.startsWith("plugin:event|")) return command === "plugin:event|listen" ? 1 : null
    const given = withBrowse(answer)(command, payload)
    if (given !== undefined) return given
    if (command === "planning_library_criteria") return { criteria: VALUES, revision: 1 }
    if (command === "library_new_captures") return { locations: [] }
    if (["library_list_locations", "library_list_operations", "library_list_sessions", "import_list"].includes(command)) return []
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
    return null
  })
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

describe("Home overflow (J18 S6)", () => {
  it("links Pending work past five rows to every session", async () => {
    const needsTarget = ["a", "b", "c", "d", "e", "f", "g"].map((id) => ({ session: summary(id), actions: [] }))
    host((command) => (command === "home_dashboard" ? dashboard({ topLine: { needsTarget: 7, notInAnyProject: 0, needsCalibration: 0 }, newSessions: { needsTarget, notInProject: [], unreviewed: [], readyToAdd: [] } }) : undefined))
    const { router, user } = renderHome()
    await user.click(await screen.findByRole("button", { name: m.home_all({ count: "7" }) }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions"))
  })

  it("keeps Status to five rows and links each list that is cut", async () => {
    host((command) => {
      if (command === "home_dashboard") return dashboard({ runningWork: [1, 2, 3, 4, 5].map(scan) })
      if (command === "library_list_locations") return [1, 2, 3, 4].map(location)
      return undefined
    })
    renderHome()
    const status = (await screen.findByRole("heading", { name: m.home_status() })).closest("section") as HTMLElement
    expect(await within(status).findByRole("button", { name: m.home_all_jobs({ count: "5" }) })).toBeInTheDocument()
    expect(within(status).getByRole("button", { name: m.home_all_locations({ count: "4" }) })).toBeInTheDocument()
    // Four jobs and one location: five body rows between both lists.
    const rows = within(status).getAllByRole("row").filter((r) => within(r).queryAllByRole("columnheader").length === 0)
    expect(rows).toHaveLength(5)
  })
})

describe("Home unread pending work (J18 S7)", () => {
  it("shows an error with Retry, not first-run guidance, when the calibration list is unread", async () => {
    host((command) => {
      if (command === "home_dashboard") return dashboard({ topLine: { needsTarget: 0, notInAnyProject: 0, needsCalibration: 2 } })
      if (command === "library_list_sessions") throw new Error("read refused")
      return undefined
    })
    renderHome()
    expect(await screen.findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(screen.queryByText(m.home_import_to_start())).toBeNull()
  })

  it("still guides a library with nothing pending to Import, without the deadlines notice", async () => {
    host((command) => (command === "home_dashboard" ? dashboard() : undefined))
    renderHome()
    expect(await screen.findByText(m.home_import_to_start())).toBeInTheDocument()
    expect(screen.getByRole("button", { name: "Import…" })).toBeInTheDocument()
    expect(screen.queryByText("Goal deadlines and calibration processes isn't available yet.")).toBeNull()
  })
})

describe("Home links open the list Home counted (review of 840110f7)", () => {
  it("opens Pending work as exactly its sessions, mixed kinds, not an unrelated one", async () => {
    const needsTarget = ["a", "b", "c", "d", "e", "f"].map((id) => ({ session: summary(id), actions: [] }))
    const notInProject = [{ session: summary("g"), actions: [] }]
    host((command) => {
      if (command === "home_dashboard") return dashboard({ topLine: { needsTarget: 6, notInAnyProject: 1, needsCalibration: 0 }, newSessions: { needsTarget, notInProject, unreviewed: [], readyToAdd: [] } })
      if (command === "library_list_sessions") return [...["a", "b", "c", "d", "e", "f", "g"].map(summary), summary("unrelated")]
      return undefined
    })
    const { router, user } = renderHome()
    await user.click(await screen.findByRole("button", { name: m.home_all({ count: "7" }) }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions"))
    expect(router.state.location.search).toMatchObject({ pending: "1" })
    const table = await screen.findByRole("table", { name: m.sessions_table_label({ filter: m.sessions_filter_all() }) })
    await waitFor(() => expect(within(table).getAllByRole("row").filter((r) => within(r).queryAllByRole("columnheader").length === 0)).toHaveLength(7))
  })

  it("opens a pending session that sits beyond the first 500 sessions", async () => {
    const needsTarget = ["a", "b", "c", "d", "e", "f"].map((id) => ({ session: summary(id), actions: [] }))
    const deep = summary("deep")
    const everySession = [...Array.from({ length: 600 }, (_, i) => summary(`other-${i}`)), ...needsTarget.map((n) => n.session), deep]
    host((command, payload) => {
      if (command === "home_dashboard") return dashboard({ topLine: { needsTarget: 7, notInAnyProject: 0, needsCalibration: 0 }, newSessions: { needsTarget: [...needsTarget, { session: deep, actions: [] }], notInProject: [], unreviewed: [], readyToAdd: [] } })
      if (command === "library_list_sessions") {
        const { offset, limit } = payload as { offset: number; limit: number }
        return everySession.slice(offset, offset + limit)
      }
      return undefined
    })
    const { user } = renderHome()
    await user.click(await screen.findByRole("button", { name: m.home_all({ count: "7" }) }))
    const table = await screen.findByRole("table", { name: m.sessions_table_label({ filter: m.sessions_filter_all() }) })
    await waitFor(() => expect(within(table).getAllByRole("row").filter((r) => within(r).queryAllByRole("columnheader").length === 0)).toHaveLength(7))
  })

  // Calibration sessions fill page 1 (500) and then page 2 is refused: a failed later page is an error with Retry, never an empty list.
  const failingSecondPage = (command: string, payload: unknown) => {
    if (command === "home_dashboard") return dashboard({ topLine: { needsTarget: 0, notInAnyProject: 0, needsCalibration: 600 } })
    if (command === "library_list_sessions") {
      const { offset, limit, filter } = payload as { offset: number; limit: number; filter: string | null }
      if (filter !== "needs_calibration") return [summary("a")]
      if (offset > 0) throw new Error("page 2 refused")
      return Array.from({ length: limit }, (_, i) => summary(`cal-${i}`))
    }
    return undefined
  }

  it("shows an error with Retry, not No light sessions, when a later calibration page fails on Sessions", async () => {
    host(failingSecondPage)
    const { user } = renderHome()
    await user.click(await screen.findByRole("button", { name: m.home_all({ count: "600" }) }))
    expect(await screen.findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(screen.queryByText(m.sessions_empty_all())).toBeNull()
  })

  it("shows an error with Retry on Home Pending work when a later calibration page fails", async () => {
    host(failingSecondPage)
    renderHome()
    const pending = (await screen.findByRole("heading", { name: m.home_pending_work() })).closest("section") as HTMLElement
    expect(await within(pending).findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
  })

  it("sends All jobs to the running list, not to history", async () => {
    host((command) => (command === "home_dashboard" ? dashboard({ runningWork: [1, 2, 3, 4, 5, 6].map(scan) }) : undefined))
    const { router, user } = renderHome()
    await user.click(await screen.findByRole("button", { name: m.home_all_jobs({ count: "6" }) }))
    await waitFor(() => expect(router.state.location.pathname).toBe("/activity"))
    expect(router.state.location.search).toMatchObject({ running: "1" })
  })

  it("keeps a readable row and shows the calibration list's own error with Retry", async () => {
    host((command) => {
      if (command === "home_dashboard") return dashboard({ topLine: { needsTarget: 1, notInAnyProject: 0, needsCalibration: 2 }, newSessions: { needsTarget: [{ session: summary("a"), actions: [] }], notInProject: [], unreviewed: [], readyToAdd: [] } })
      if (command === "library_list_sessions") throw new Error("read refused")
      return undefined
    })
    renderHome()
    const pending = (await screen.findByRole("heading", { name: m.home_pending_work() })).closest("section") as HTMLElement
    expect(await within(pending).findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(within(pending).getByText(m.home_pending_group({ group: m.sessions_filter_needs_target(), count: "1" }))).toBeInTheDocument()
  })
})

const goalProject = (id: string, name: string, pendingChanges: number) => ({
  project: { id, name, lifecycle: "open", revision: 1, subjects: [], rigCount: 0, goalCount: 0 },
  goals: [],
  pendingChanges,
  next: { kind: "apply_changes", changes: pendingChanges },
  nightsLeft: null,
  deadline: null,
})

describe("Home Pending work, Open work and empty states (PRJ-AC-20, PRJ-FR-32, PRJ-FR-22)", () => {
  it("lists three sessions needing a Target and two not in a Project, with the row actions and no summary line", async () => {
    const needsTarget = ["a", "b", "c"].map((id) => ({ session: summary(id), actions: [{ kind: "choose_target" }] }))
    const notInProject = ["d", "e"].map((id) => ({ session: summary(id), actions: [{ kind: "create_project" }, { kind: "add_to_project" }] }))
    host((command) => (command === "home_dashboard" ? dashboard({ topLine: { needsTarget: 3, notInAnyProject: 2, needsCalibration: 0 }, newSessions: { needsTarget, notInProject, unreviewed: [], readyToAdd: [] } }) : undefined))
    const { user } = renderHome()
    const pending = (await screen.findByRole("heading", { name: m.home_pending_work() })).closest("section") as HTMLElement
    await waitFor(() => expect(within(pending).getAllByRole("button", { name: m.session_choose_target() })).toHaveLength(3))
    // Each group names its count, from the library's own top line.
    expect(within(pending).getByText(m.home_pending_group({ group: m.sessions_filter_needs_target(), count: "3" }))).toBeInTheDocument()
    expect(within(pending).getByText(m.home_pending_group({ group: m.sessions_filter_not_in_project(), count: "2" }))).toBeInTheDocument()
    // Create Project is each not-in-a-Project row's primary action; Add to Project is in its row menu.
    expect(within(pending).getAllByRole("button", { name: m.newproject_create() })).toHaveLength(2)
    await user.click(pending.querySelectorAll("[data-row-actions]")[3] as HTMLElement)
    expect(await screen.findByRole("menuitem", { name: new RegExp(`^${m.session_add_to_project()}`) })).toBeInTheDocument()
    // No summary line: the page title is followed straight by the sections, so no text sits outside a section.
    const main = pending.parentElement as HTMLElement
    const outside = [...main.querySelectorAll("p")].filter((p) => !p.closest("section"))
    expect(outside).toHaveLength(0)
  })

  it("shows each Open work row's pending-change count", async () => {
    host((command) => (command === "home_dashboard" ? dashboard({ projects: [goalProject("p1", "Veil", 4)] }) : undefined))
    renderHome()
    const open = (await screen.findByRole("heading", { name: m.home_open_work() })).closest("section") as HTMLElement
    const row = (await within(open).findByText("Veil")).closest("tr") as HTMLElement
    const cells = within(row).getAllByRole("cell")
    expect(cells.some((c) => c.textContent === "4")).toBe(true)
    expect(within(open).getByRole("columnheader", { name: m.project_pending_changes() })).toBeInTheDocument()
  })

  it("opens the Project when an Open work row is clicked, whatever its Next action is", async () => {
    const review = { ...goalProject("p1", "Veil", 0), next: { kind: "review_new_frames", sessions: 4 } }
    host((command) => (command === "home_dashboard" ? dashboard({ projects: [review] }) : undefined))
    const { router, user } = renderHome()
    const open = (await screen.findByRole("heading", { name: m.home_open_work() })).closest("section") as HTMLElement
    await user.click(await within(open).findByText("Veil"))
    await waitFor(() => expect(router.state.location.pathname).toBe("/projects/p1"))
  })

  it("offers Add a Goal over the open Projects when Tonight has no goals", async () => {
    host((command) => (command === "home_dashboard" ? dashboard({ projects: [goalProject("p1", "Veil", 0)], tonight: { ...tonight, unavailableReason: null, goals: [] } }) : undefined))
    const { user } = renderHome()
    expect(await screen.findByText(m.home_no_unfinished_goals())).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.home_add_a_goal() }))
    expect(await screen.findByRole("menuitem", { name: "Veil" })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.newproject_open_ellipsis() })).toBeNull()
  })

  it("reads the PRJ-FR-22 first-run copy in Pending ingestions", async () => {
    host((command) => (command === "home_dashboard" ? dashboard() : undefined))
    renderHome()
    expect(await screen.findByText(m.home_add_captures_location())).toBeInTheDocument()
    expect(screen.getByText("Add a Captures location to find new captures.")).toBeInTheDocument()
  })
})

const dueProject = (id: string, name: string, nightsLeft: number | null) => ({
  ...goalProject(id, name, 0),
  nightsLeft,
  deadline: nightsLeft === null ? null : { subjectId: "s", deadline: { kind: "finish_by", night: "2026-12-31" }, state: "open", nightsLeft, opensIn: 0 },
})

describe("Home Open work deadlines and calibration processes (PRJ-FR-17 section 3, PRJ-FR-23, PRJ-AC-33)", () => {
  it("shows nights left and ranks a dated Project above an undated one", async () => {
    // Sent in the wrong order on purpose: the page sorts, it does not trust arrival order.
    host((command) => (command === "home_dashboard" ? dashboard({ projects: [dueProject("p0", "Aaa undated", null), dueProject("p2", "Zzz later", 40), dueProject("p1", "Mmm soon", 12)] }) : undefined))
    renderHome()
    const open = (await screen.findByRole("heading", { name: m.home_open_work() })).closest("section") as HTMLElement
    await within(open).findByText("Mmm soon")
    const names = within(open).getAllByRole("rowheader").map((c) => c.textContent ?? "")
    expect(names.map((n) => ["Mmm soon", "Zzz later", "Aaa undated"].find((x) => n.includes(x)))).toEqual(["Mmm soon", "Zzz later", "Aaa undated"])
    const soon = (within(open).getByText("Mmm soon").closest("tr") as HTMLElement).textContent
    expect(soon).toContain(m.domain_window_nights_left({ count: 12, n: "12" }))
    expect((within(open).getByText("Aaa undated").closest("tr") as HTMLElement).textContent).toContain(m.domain_window_none())
  })

  it("names a passed finish-by deadline as such, not as a season over", async () => {
    const passed = (kind: "finish_by" | "season") => ({
      ...goalProject(`p-${kind}`, kind === "season" ? "Season row" : "Finish row", 0),
      deadline: { subjectId: "s", deadline: kind === "season" ? { kind, from: "2026-08-01", to: "2026-09-01" } : { kind, night: "2026-09-01" }, state: "passed", nightsLeft: 0, opensIn: 0 },
    })
    host((command) => (command === "home_dashboard" ? dashboard({ projects: [passed("finish_by"), passed("season")] }) : undefined))
    renderHome()
    const open = (await screen.findByRole("heading", { name: m.home_open_work() })).closest("section") as HTMLElement
    const finish = (await within(open).findByText("Finish row")).closest("tr") as HTMLElement
    expect(finish.textContent).toContain(m.domain_window_finish_by_passed())
    expect(finish.textContent).not.toContain(m.domain_window_season_over())
    expect((within(open).getByText("Season row").closest("tr") as HTMLElement).textContent).toContain(m.domain_window_season_over())
  })

  it("breaks ties by name: equal nights left and undated Projects, sent in reverse name order", async () => {
    const rows = [dueProject("p6", "Undated B", null), dueProject("p5", "Undated A", null), dueProject("p4", "Tied B", 5), dueProject("p3", "Tied A", 5), dueProject("p2", "Soon", 2)]
    host((command) => (command === "home_dashboard" ? dashboard({ projects: rows }) : undefined))
    renderHome()
    const open = (await screen.findByRole("heading", { name: m.home_open_work() })).closest("section") as HTMLElement
    await within(open).findByText("Soon")
    const order = ["Soon", "Tied A", "Tied B", "Undated A", "Undated B"]
    const names = within(open).getAllByRole("rowheader").map((c) => order.find((x) => (c.textContent ?? "").includes(x)))
    expect(names).toEqual(order)
  })

  it("lists a calibration process with its next step, and shows no Unavailable placeholder", async () => {
    const process = { processId: "pr1", sessionId: "s1", kind: "flat", status: "awaiting_stack", current: "stack", failure: null, stepsDone: 0, stepsTotal: 5, projectIds: [] }
    host((command) => (command === "home_dashboard" ? dashboard({ calibrationProcesses: [process] }) : undefined))
    renderHome()
    const open = (await screen.findByRole("heading", { name: m.home_open_work() })).closest("section") as HTMLElement
    const row = (await within(open).findByText(m.calibration_kind_flat())).closest("tr") as HTMLElement
    expect(within(row).getByRole("button", { name: m.calibration_step_stack() })).toBeInTheDocument()
    expect(within(row).getByText("0/5")).toBeInTheDocument()
    expect(open.textContent).not.toMatch(/unavailable/i)
  })
})
