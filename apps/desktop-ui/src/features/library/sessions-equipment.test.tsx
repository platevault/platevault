/**
 * Sessions on the equipment dimension (specs/073-equipment-browse US1, US2): the
 * Rig facet, the Rig column, Group by Rig and the `?rig=` link, against a mocked
 * `library_sessions_browse`. The mock host here is a small stand-in for the
 * library's read (it narrows, orders, groups and counts as the contract says),
 * so these prove what the page sends and shows, and that it narrows, sorts and
 * groups nothing itself. The library's own answers are tested in Rust.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { IssueSeverity, SessionBrowse, SessionBrowseQuery, SessionRig, SessionSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { routeSearch, stringifySearch } from "@/lib/route-contract"
import { SessionsPage } from "./sessions-page"

const RED: SessionRig = { equipmentId: "11111111-1111-4111-8111-111111111111", name: "RedCat 51" }
const ESP: SessionRig = { equipmentId: "22222222-2222-4222-8222-222222222222", name: "Esprit 100" }
/** Every saved rig, in the library's name order. */
const SAVED = [ESP, RED]

const STATUS_KEYS = ["needs_review", "needs_target", "not_in_any_project", "needs_calibration", "trashed", "duplicates"] as const
type Status = (typeof STATUS_KEYS)[number]

/** One session of the mock library: its confirmed rig (null: No rig), the Status lists it belongs to, and the issues it holds (`own` and `member` live severities; `dismissed` a dismissed one). */
interface Fixture {
  id: string
  night: string
  rig: SessionRig | null
  lists?: Status[]
  trashedOnly?: boolean
  issued?: boolean
  own?: IssueSeverity[]
  member?: IssueSeverity[]
  dismissed?: boolean
  /** A stacked image among the lights: its integration count, or "master" (F-16). */
  stack?: number | "master"
}

const keyOf = (f: Fixture) => `capture-v1|type=light|night=${f.night}@date-loc-noon|filter=Ha|exposure_s=300${f.stack === undefined ? "" : `|stacked=${f.stack}`}|id=${f.id}`

function summary(f: Fixture): SessionSummary {
  return {
    session: { id: f.id, key: keyOf(f), groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: "date-loc-noon" },
    locationIds: [],
    assetCount: 1,
    captureCount: 1,
    availability: "available",
    lastObservedAt: null,
    provisional: false,
    successors: [],
    rig: f.rig,
  } as SessionSummary
}

/** What the library answers for `query` over `fixtures` (contract: library-sessions-equipment.md). */
function browseOf(fixtures: Fixture[], query: SessionBrowseQuery): SessionBrowse {
  const needle = query.search?.trim().toLowerCase() ?? ""
  const ids = query.rig?.equipmentIds ?? []
  const rigged = (f: Fixture) => !query.rig || (f.rig ? ids.includes(f.rig.equipmentId) : (query.rig.includeNoRig ?? false))
  const found = (f: Fixture) => needle === "" || keyOf(f).toLowerCase().includes(needle) || (f.rig?.name.toLowerCase().includes(needle) ?? false)
  const listed = (f: Fixture) => query.sessionIds === null || query.sessionIds === undefined || query.sessionIds.includes(f.id)
  const live = (f: Fixture) => f.issued === true || (f.own ?? []).length > 0
  const bySeverity = (f: Fixture) => (f.own ?? []).includes(query.severity!) || (query.libraryIssues === true && (f.member ?? []).includes(query.severity!))
  // Show dismissed and a severity each replace With issues, as the library's read does.
  const issued = (f: Fixture) => (query.dismissedIssues ? f.dismissed === true : query.severity ? bySeverity(f) : !query.withIssues || live(f))
  const inStatus = (f: Fixture, status: SessionBrowseQuery["status"]) => (status === "trashed" ? f.trashedOnly === true || (f.lists ?? []).includes("trashed") : f.trashedOnly !== true && (!status || (f.lists ?? []).includes(status)))
  const count = (status: SessionBrowseQuery["status"]) => fixtures.filter((f) => inStatus(f, status) && rigged(f) && found(f) && listed(f) && issued(f)).length
  const selected = fixtures.filter((f) => inStatus(f, query.status))
  const matched = selected.filter((f) => rigged(f) && found(f) && listed(f) && issued(f))
  const sign = query.sort?.descending ? -1 : 1
  const byRig = (a: Fixture, b: Fixture, direction: number) => (a.rig && b.rig ? direction * (a.rig.name.localeCompare(b.rig.name) || a.rig.equipmentId.localeCompare(b.rig.equipmentId)) : a.rig ? -1 : b.rig ? 1 : 0)
  const byNight = (a: Fixture, b: Fixture) => b.night.localeCompare(a.night)
  const ordered = [...matched].sort((a, b) => {
    const group = query.group === "rig" ? byRig(a, b, 1) : query.group === "night" ? byNight(a, b) : 0
    if (group !== 0) return group
    return query.sort?.column === "rig" ? byRig(a, b, sign) : byNight(a, b) * (query.sort?.column === "night" ? -sign : -1)
  })
  const groups: { key: string | null; count: number }[] = []
  if (query.group && query.group !== "none") {
    for (const f of ordered) {
      const key = query.group === "rig" ? (f.rig?.equipmentId ?? null) : f.night
      const group = groups.find((g) => g.key === key)
      if (group) group.count += 1
      else groups.push({ key, count: 1 })
    }
  }
  const inScope = (f: Fixture) => found(f) && listed(f) && issued(f)
  const rigCount = (rig: SessionRig | null) => selected.filter((f) => inScope(f) && (rig ? f.rig?.equipmentId === rig.equipmentId : f.rig === null)).length
  const start = query.after ? ordered.findIndex((f) => f.id === query.after) + 1 : 0
  const page = ordered.slice(start, start + (query.limit === 0 ? 1000 : query.limit))
  return {
    rows: page.map(summary),
    total: ordered.length,
    next: start + page.length < ordered.length ? (page.at(-1)?.id ?? null) : null,
    groups,
    facets: {
      status: { all: count(null), needsReview: count("needs_review"), needsTarget: count("needs_target"), notInAnyProject: count("not_in_any_project"), needsCalibration: count("needs_calibration"), trashed: count("trashed"), duplicates: count("duplicates") },
      rig: [...SAVED.map((r) => ({ equipmentId: r.equipmentId, name: r.name, count: rigCount(r) })), { equipmentId: null, name: null, count: rigCount(null) }],
      withIssues: selected.filter((f) => rigged(f) && found(f) && listed(f) && (query.severity ? bySeverity(f) : live(f))).length,
      quality: { unreviewed: 0, usable: 0, unusable: 0 },
    },
  }
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

/** The library's issue list over the fixtures: a pin-drift on each session that holds a live issue or a dismissed one. */
function issuesOf(fixtures: Fixture[]) {
  const issue = (f: Fixture) => ({ id: `drift-${f.id}`, fingerprint: `fp-${f.id}`, kind: "pin-drift", severity: "danger", count: 1, bytes: null, name: null, owner: { kind: "session", id: f.id }, page: { kind: "sessions" }, dismissable: true })
  const live = fixtures.filter((f) => f.issued === true)
  return { issues: live.map(issue), dismissed: fixtures.filter((f) => f.dismissed === true).map(issue), counts: { danger: live.length, warning: 0, info: 0 }, pages: [] }
}

const sent: SessionBrowseQuery[] = []
/** The last read the table itself sent: the member reads behind the row issues carry no sort. */
const main = () => sent.filter((q) => q.sort !== undefined).at(-1)

/** The mock library over `fixtures`; `reply` overrides what a browse read answers (a test that wants a response of its own). */
function library(fixtures: Fixture[], reply?: (query: SessionBrowseQuery) => SessionBrowse, extra?: (command: string, args?: unknown) => unknown) {
  sent.length = 0
  mockIPC((command, args) => {
    if (command === "plugin:event|listen") return 1
    if (command === "library_sessions_browse") {
      const { query } = args as { query: SessionBrowseQuery }
      // The command takes `Vec<Uuid>`: anything else fails to deserialize before the library answers.
      if ((query.rig?.equipmentIds ?? []).some((id) => !UUID.test(id)) || (query.sessionIds ?? []).some((id) => !UUID.test(id))) throw new Error("invalid args `query` for command `library_sessions_browse`")
      sent.push(query)
      return reply ? reply(query) : browseOf(fixtures, query)
    }
    if (command === "library_dismiss_issue" || command === "library_restore_issue") {
      const { fingerprint } = args as { fingerprint: string }
      const f = fixtures.find((x) => `fp-${x.id}` === fingerprint)
      if (f) Object.assign(f, command === "library_dismiss_issue" ? { issued: false, dismissed: true } : { issued: true, dismissed: false })
      return null
    }
    const given = extra?.(command, args)
    if (given !== undefined) return given
    if (command === "library_issues") return issuesOf(fixtures)
    if (command === "library_list_locations" || command === "library_list_operations") return []
    return null
  })
}

function renderAt(path: string) {
  const root = createRootRoute({ component: () => <Outlet /> })
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/sessions", component: () => <SessionsPage newProject={() => null} />, validateSearch: routeSearch("/sessions") })])
  const router = createRouter({ routeTree: tree, stringifySearch, history: createMemoryHistory({ initialEntries: [path] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { router, user: userEvent.setup() }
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

const fx = (id: string, rig: SessionRig | null, extra: Partial<Fixture> = {}): Fixture => ({ id, night: "2026-09-10", rig, ...extra })
/** EQB-AC-01: 12 light sessions, 7 on RedCat, 3 on Esprit and 2 with no confirmed rig. */
const TWELVE = [
  ...Array.from({ length: 7 }, (_, i) => fx(`red-${i}`, RED)),
  ...Array.from({ length: 3 }, (_, i) => fx(`esp-${i}`, ESP)),
  ...Array.from({ length: 2 }, (_, i) => fx(`none-${i}`, null)),
]

const dataRows = () => screen.getAllByRole("rowheader").map((row) => row.closest("tr") as HTMLElement)
const rowText = () => dataRows().map((row) => row.textContent ?? "")
/** The session rows only: a group's header row has a row header and no data cells. */
const sessionRows = () => dataRows().filter((row) => within(row).queryAllByRole("cell").length > 1)
const rigButton = async () => (await screen.findAllByRole("button", { name: new RegExp(`^${m.sessions_column_rig()}`) })).find((b) => b.getAttribute("aria-haspopup") === "menu") as HTMLElement
const rigOption = (label: string, count: number) => screen.findByRole("menuitemcheckbox", { name: new RegExp(`^${label}\\s*${count}$`) })

describe("Sessions › Rig facet (EQB US1)", () => {
  it("lists each rig and No rig with its count, narrows to a picked rig and to two, and keeps the counts (EQB-AC-01, -13)", async () => {
    library(TWELVE)
    const { user, router } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(12))
    await user.click(await rigButton())
    expect(await rigOption("Esprit 100", 3)).toBeInTheDocument()
    expect(await rigOption("RedCat 51", 7)).toBeInTheDocument()
    expect(await rigOption(m.session_no_rig(), 2)).toBeInTheDocument()
    await user.click(await rigOption("RedCat 51", 7))
    await waitFor(() => expect(dataRows()).toHaveLength(7))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["11111111-1111-4111-8111-111111111111"], includeNoRig: false } })
    expect(router.state.location.searchStr).toBe("?rig=11111111-1111-4111-8111-111111111111")
    // The facet keeps counting each rig, not the union; the menu stays open for the second pick.
    await user.click(await rigOption("Esprit 100", 3))
    await waitFor(() => expect(dataRows()).toHaveLength(10))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222"], includeNoRig: false } })
    expect(router.state.location.searchStr).toBe("?rig=11111111-1111-4111-8111-111111111111&rig=22222222-2222-4222-8222-222222222222")
    expect(await rigOption("RedCat 51", 7)).toBeInTheDocument()
    expect(await rigOption(m.session_no_rig(), 2)).toBeInTheDocument()
  })

  it("lists the sessions without a confirmed rig under No rig, as ?rig=none (EQB-AC-04)", async () => {
    library(TWELVE)
    const { user, router } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(12))
    await user.click(await rigButton())
    await user.click(await rigOption(m.session_no_rig(), 2))
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    expect(main()).toMatchObject({ rig: { equipmentIds: [], includeNoRig: true } })
    expect(router.state.location.searchStr).toBe("?rig=none")
  })

  it("combines the rig with the Status option and counts each Rig option inside it (EQB-AC-02)", async () => {
    const lists: Fixture[] = [fx("a", RED, { lists: ["needs_calibration"] }), fx("b", RED), fx("c", ESP, { lists: ["needs_calibration"] }), fx("d", ESP, { lists: ["needs_calibration"] }), fx("e", null)]
    library(lists)
    const { user } = renderAt("/sessions?filter=needs-calibration&rig=11111111-1111-4111-8111-111111111111")
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ status: "needs_calibration", rig: { equipmentIds: ["11111111-1111-4111-8111-111111111111"] } })
    await user.click(await rigButton())
    // Each Rig option counts the sessions that need calibration on that rig.
    expect(await rigOption("Esprit 100", 2)).toBeInTheDocument()
    expect(await rigOption("RedCat 51", 1)).toBeInTheDocument()
    expect(await rigOption(m.session_no_rig(), 0)).toBeInTheDocument()
    await user.keyboard("{Escape}")
    // Each Status option counts the RedCat sessions in it, over its own members.
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.sessions_facet_status()}`) }))
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.sessions_filter_needs_calibration()}\\s*1$`) })).toBeInTheDocument()
  })

  it("combines the rig with the issues facet (EQB-FR-02)", async () => {
    library([fx("a", RED, { issued: true }), fx("b", RED), fx("c", ESP, { issued: true })])
    renderAt("/sessions?issues=with-issues&rig=11111111-1111-4111-8111-111111111111")
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ withIssues: true, rig: { equipmentIds: ["11111111-1111-4111-8111-111111111111"] } })
  })

  it("keeps ?rig= across a reload and drops an id that names no saved rig from the URL (EQB-AC-06)", async () => {
    library(TWELVE)
    const { router } = renderAt("/sessions?rig=11111111-1111-4111-8111-111111111111&rig=gone&rig=none")
    await waitFor(() => expect(router.state.location.searchStr).toBe("?rig=11111111-1111-4111-8111-111111111111&rig=none"))
    await waitFor(() => expect(dataRows()).toHaveLength(9))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["11111111-1111-4111-8111-111111111111"], includeNoRig: true } })
  })

  it("shows every row the library returns and narrows none itself (EQB-FR-03)", async () => {
    // The answer ignores the search: the page still lists both rows, and sends the text.
    library([], () => ({ rows: [summary(fx("one", RED)), summary(fx("two", ESP))], total: 2, groups: [], facets: { status: { all: 2, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [{ equipmentId: "11111111-1111-4111-8111-111111111111", name: "RedCat 51", count: 2 }, { equipmentId: "22222222-2222-4222-8222-222222222222", name: "Esprit 100", count: 0 }], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } }, next: null }))
    renderAt("/sessions?q=zzz&rig=11111111-1111-4111-8111-111111111111")
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    expect(main()).toMatchObject({ search: "zzz", rig: { equipmentIds: ["11111111-1111-4111-8111-111111111111"] } })
  })

  it("asks the library for a rig's sessions, first page, and shows what it returns (EQB-AC-03)", async () => {
    library([], () => ({ rows: Array.from({ length: 12 }, (_, i) => summary(fx(`esp-${i}`, ESP))), total: 40, groups: [], facets: { status: { all: 40, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [{ equipmentId: "22222222-2222-4222-8222-222222222222", name: "Esprit 100", count: 40 }], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } }, next: null }))
    renderAt("/sessions?rig=22222222-2222-4222-8222-222222222222")
    await waitFor(() => expect(dataRows()).toHaveLength(12))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["22222222-2222-4222-8222-222222222222"] }, after: null, limit: 500 })
  })
})

describe("Sessions › Status counts (EQB-AC-23)", () => {
  // L1 and L2 hold Live frames; T holds Trashed frames only.
  const RIGGED = [fx("l1", RED), fx("l2", RED), fx("t", RED, { trashedOnly: true })]

  it("reads each Status count as the library answers it, over its own members, whatever is selected", async () => {
    library(RIGGED)
    const { user } = renderAt("/sessions?rig=11111111-1111-4111-8111-111111111111")
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.sessions_facet_status()}`) }))
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.status_trashed()}\\s*1$`) })).toBeInTheDocument()
    await user.keyboard("{Escape}")
    // Selecting Trashed keeps Trashed 1 (not the selected total copied into both).
    await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.sessions_facet_status()}`) }))
    await user.click(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.status_trashed()}`) }))
    await user.click(await screen.findByRole("button", { name: m.filter_bar_facet_value({ label: m.sessions_facet_status(), value: m.status_trashed() }) }))
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.status_trashed()}\\s*1$`) })).toBeInTheDocument()
    expect(main()).toMatchObject({ status: "trashed" })
  })
})

describe("Sessions › Rig column and sort (EQB US2)", () => {
  it("shows a rig's name and No rig for any other session, suggested or needs-review included (EQB-AC-07, -25)", async () => {
    // A (suggested for Esprit) and B (needs review, no equipment id) arrive with no rig; C is confirmed on RedCat.
    library([fx("a-suggested", null), fx("b-needs-review", null), fx("c-confirmed", RED)])
    renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(3))
    const cells = (index: number) => within(dataRows()[index] as HTMLElement).getAllByRole("cell").map((c) => c.textContent)
    expect(cells(0)).toContain(m.session_no_rig())
    expect(cells(1)).toContain(m.session_no_rig())
    expect(cells(2)).toContain("RedCat 51")
    expect(cells(2)).not.toContain(m.session_no_rig())
    expect(screen.getByRole("columnheader", { name: new RegExp(m.sessions_column_rig()) })).toBeInTheDocument()
  })

  it("sorts by the library: Rig ascending then descending, No rig last both ways, the order the library returns (EQB-AC-07, -18)", async () => {
    library([fx("none", null), fx("red", RED), fx("esp", ESP)])
    const { user } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(3))
    const header = () => within(screen.getByRole("columnheader", { name: new RegExp(m.sessions_column_rig()) })).getByRole("button")
    await user.click(header())
    await waitFor(() => expect(main()?.sort).toEqual({ column: "rig", descending: false }))
    await waitFor(() => expect(rowText().map((t) => (t.includes("Esprit") ? "esp" : t.includes("RedCat") ? "red" : "none"))).toEqual(["esp", "red", "none"]))
    await user.click(header())
    await waitFor(() => expect(main()?.sort).toEqual({ column: "rig", descending: true }))
    await waitFor(() => expect(rowText().map((t) => (t.includes("Esprit") ? "esp" : t.includes("RedCat") ? "red" : "none"))).toEqual(["red", "esp", "none"]))
  })

  it("keeps the library's order when the rows arrive in an order the column's own values would reorder", async () => {
    library([], () => ({ rows: [summary(fx("z", RED)), summary(fx("a", ESP))], total: 2, groups: [], facets: { status: { all: 2, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } }, next: null }))
    const { user } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    await user.click(within(screen.getByRole("columnheader", { name: new RegExp(m.sessions_column_rig()) })).getByRole("button"))
    await waitFor(() => expect(main()?.sort?.column).toBe("rig"))
    expect(rowText()[0]).toContain("RedCat 51")
  })

  it("shows the Rig column by default (EQB-FR-08)", async () => {
    library(TWELVE)
    renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(12))
    expect(screen.getByRole("columnheader", { name: new RegExp(m.sessions_column_rig()) })).toBeInTheDocument()
  })
})

describe("Sessions › Group by Rig and search (EQB US2)", () => {
  it("groups by rig, with each header counting the whole matched set from the library's group totals (EQB-AC-08, -19)", async () => {
    // The page holds three rows; the library counts 600 on RedCat and 19 on no rig.
    library([], () => ({
      rows: [summary(fx("e", ESP)), summary(fx("r1", RED)), summary(fx("r2", RED))],
      total: 620,
      groups: [
        { key: "22222222-2222-4222-8222-222222222222", count: 1 },
        { key: "11111111-1111-4111-8111-111111111111", count: 600 },
        { key: null, count: 19 },
      ],
      facets: { status: { all: 620, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } },
      next: null,
    }))
    const { user, router } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(3))
    await user.click(screen.getByRole("button", { name: m.filter_bar_facet_value({ label: m.sessions_group(), value: m.sessions_group_none() }) }))
    await user.click(await screen.findByRole("menuitemradio", { name: m.sessions_group_rig() }))
    await waitFor(() => expect(router.state.location.search).toMatchObject({ group: "rig" }))
    expect(main()).toMatchObject({ group: "rig" })
    const table = screen.getByRole("table")
    expect(await within(table).findByText(m.sessions_group_rig_count({ rig: "Esprit 100", count: 1 }))).toBeInTheDocument()
    expect(within(table).getByText(m.sessions_group_rig_count({ rig: "RedCat 51", count: 600 }))).toBeInTheDocument()
  })

  it("puts the sessions without a rig in a last No rig group (EQB-AC-08)", async () => {
    library([fx("none", null), fx("red", RED)])
    renderAt("/sessions?group=rig")
    const table = await screen.findByRole("table")
    expect(await within(table).findByText(m.sessions_group_rig_count({ rig: "RedCat 51", count: 1 }))).toBeInTheDocument()
    const headers = within(table).getAllByRole("row").map((r) => r.textContent ?? "")
    const last = headers.findIndex((t) => t.includes(m.sessions_group_rig_count({ rig: m.session_no_rig(), count: 1 })))
    expect(last).toBeGreaterThan(headers.findIndex((t) => t.includes("RedCat 51 ·")))
  })

  it("sends the search to the library and counts every facet under it (EQB-AC-09, -17, -20)", async () => {
    library([...Array.from({ length: 5 }, (_, i) => fx(`red-${i}`, RED)), fx("esp", ESP)])
    const { user } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(6))
    await user.type(await screen.findByRole("searchbox", { name: m.sessions_search() }), "esprit")
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ search: "esprit" })
    await user.click(await rigButton())
    expect(await rigOption("Esprit 100", 1)).toBeInTheDocument()
    expect(await rigOption("RedCat 51", 0)).toBeInTheDocument()
    expect(await rigOption(m.session_no_rig(), 0)).toBeInTheDocument()
  })

  it("shows a renamed rig by its new name in the column, the facet and the group header (EQB-AC-10)", async () => {
    const renamed = { equipmentId: "11111111-1111-4111-8111-111111111111", name: "RedCat 51 v2" }
    library([], () => ({
      rows: [summary(fx("r", renamed))],
      total: 1,
      groups: [{ key: "11111111-1111-4111-8111-111111111111", count: 1 }],
      facets: { status: { all: 1, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [{ equipmentId: "11111111-1111-4111-8111-111111111111", name: "RedCat 51 v2", count: 1 }], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } },
      next: null,
    }))
    const { user } = renderAt("/sessions?group=rig")
    const table = await screen.findByRole("table")
    expect(await within(table).findByText(m.sessions_group_rig_count({ rig: "RedCat 51 v2", count: 1 }))).toBeInTheDocument()
    expect(within(table).getAllByText("RedCat 51 v2").length).toBeGreaterThan(0)
    await user.click(await rigButton())
    expect(await rigOption("RedCat 51 v2", 1)).toBeInTheDocument()
  })
})

const statusButton = (value?: string) => screen.findByRole("button", { name: value ? m.filter_bar_facet_value({ label: m.sessions_facet_status(), value }) : new RegExp(`^${m.sessions_facet_status()}`) })
const issuesButton = () => screen.findByRole("button", { name: new RegExp(`^${m.issues_title()}`) })
const rowMenu = async (user: ReturnType<typeof renderAt>["user"], index = 0) => user.click(within(dataRows()[index] as HTMLElement).getAllByRole("button").at(-1) as HTMLElement)
const uuid = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`

describe("Sessions › Trashed shows the browse's sessions (EQB-AC-23)", () => {
  const RIGGED = [fx("l1", RED), fx("l2", RED), fx("t", RED, { trashedOnly: true }), fx("te", ESP, { trashedOnly: true }), fx("tn", null, { trashedOnly: true })]

  it("keeps the selected rig when Status switches to Trashed: its session alone, the total and the Rig facet", async () => {
    library(RIGGED)
    const { user } = renderAt(`/sessions?rig=${RED.equipmentId}`)
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    await user.click(await statusButton())
    await user.click(await screen.findByRole("menuitemradio", { name: new RegExp(m.status_trashed()) }))
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ status: "trashed", rig: { equipmentIds: [RED.equipmentId] } })
    expect(rowText()[0]).toContain("RedCat 51")
    expect(screen.getByText(new RegExp(m.sessions_light_count({ count: 1 })))).toBeInTheDocument()
    await user.click(await rigButton())
    expect(await rigOption("RedCat 51", 1)).toBeInTheDocument()
    expect(await rigOption("Esprit 100", 1)).toBeInTheDocument()
    expect(await rigOption(m.session_no_rig(), 1)).toBeInTheDocument()
  })

  it("counts All beside its entry whichever Status is selected", async () => {
    library(RIGGED)
    const { user } = renderAt(`/sessions?filter=trashed&rig=${RED.equipmentId}`)
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    await user.click(await statusButton(m.status_trashed()))
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`^${m.filter_bar_all()}\\s*2$`) })).toBeInTheDocument()
    await user.keyboard("{Escape}")
    await user.click(await statusButton(m.status_trashed()))
    await user.click(await screen.findByRole("menuitemradio", { name: new RegExp(`^${m.filter_bar_all()}`) }))
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    await user.click(await statusButton())
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`^${m.filter_bar_all()}\\s*2$`) })).toBeInTheDocument()
  })
})

describe("Sessions › a malformed ?rig= value never reaches the library", () => {
  it("drops it before the read and from the URL, keeping No rig", async () => {
    library(TWELVE)
    const { router } = renderAt("/sessions?rig=gone&rig=none")
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    expect(main()).toMatchObject({ rig: { equipmentIds: [], includeNoRig: true } })
    await waitFor(() => expect(router.state.location.searchStr).toBe("?rig=none"))
    expect(screen.queryByText(m.sessions_empty_all())).toBeNull()
  })
})

describe("Sessions › links narrow in the library's read, before the page is cut (EQB-FR-03, -16)", () => {
  // The only match is the 501st row, behind a full first page.
  const DEEP = [...Array.from({ length: 500 }, (_, i) => fx(`early-${i}`, RED)), fx("late", RED, { own: ["warning"], member: ["info"] })]

  it("finds a severity match on row 501, with its facet counts and rig group total", async () => {
    library(DEEP)
    const { user } = renderAt("/sessions?issues=with-issues&severity=warning&group=rig")
    await waitFor(() => expect(sessionRows()).toHaveLength(1))
    expect(main()).toMatchObject({ withIssues: true, severity: "warning", libraryIssues: false, group: "rig" })
    expect(rowText()[0]).toContain("RedCat 51")
    expect(within(screen.getByRole("table")).getByText(m.sessions_group_rig_count({ rig: "RedCat 51", count: 1 }))).toBeInTheDocument()
    expect(screen.getByText(new RegExp(m.sessions_light_count({ count: 1 })))).toBeInTheDocument()
    await user.click(await statusButton())
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`^${m.filter_bar_all()}\\s*1$`) })).toBeInTheDocument()
    await user.keyboard("{Escape}")
    await user.click(await issuesButton())
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.issues_filter_with_issues()}\\s*1$`) })).toBeInTheDocument()
    await user.keyboard("{Escape}")
    await user.click(await rigButton())
    expect(await rigOption("RedCat 51", 1)).toBeInTheDocument()
  })

  it("counts the library's counts a session is a member of only with ?library=1", async () => {
    library(DEEP)
    renderAt("/sessions?issues=with-issues&severity=info")
    await waitFor(() => expect(sent.length).toBeGreaterThan(0))
    await screen.findByText(m.issues_none())
    cleanup()
    renderAt("/sessions?issues=with-issues&severity=info&library=1")
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ severity: "info", libraryIssues: true })
  })

  it("sends Pending work's sessions to the read, so its total and counts are the library's", async () => {
    const [first, second] = [uuid(1), uuid(2)]
    const all = [...Array.from({ length: 600 }, (_, i) => fx(uuid(1000 + i), RED)), fx(first, RED), fx(second, ESP)]
    const pending = (id: string) => ({ session: summary(all.find((f) => f.id === id)!), actions: [] })
    library(all, undefined, (command) => (command === "home_dashboard" ? { topLine: { needsTarget: 2, notInAnyProject: 0, needsCalibration: 0 }, newSessions: { needsTarget: [pending(first), pending(second)], notInProject: [], unreviewed: [], readyToAdd: [] } } : undefined))
    renderAt("/sessions?pending=1&group=rig")
    await waitFor(() => expect(sessionRows()).toHaveLength(2))
    expect(main()?.sessionIds).toEqual([first, second])
    expect(sent.filter((q) => q.sort !== undefined && q.sessionIds === null)).toHaveLength(0)
    expect(screen.getByText(new RegExp(m.sessions_light_count({ count: 2 })))).toBeInTheDocument()
    const table = within(screen.getByRole("table"))
    expect(table.getByText(m.sessions_group_rig_count({ rig: "RedCat 51", count: 1 }))).toBeInTheDocument()
    expect(table.getByText(m.sessions_group_rig_count({ rig: "Esprit 100", count: 1 }))).toBeInTheDocument()
  })
})

describe("Sessions › Dismiss and Restore refresh the browse (063 FR-032-AC-01)", () => {
  it("drops a row from With issues, and its count, as soon as its last issue is dismissed", async () => {
    library([fx("a", RED, { issued: true }), fx("b", RED, { issued: true })])
    const { user } = renderAt("/sessions?issues=with-issues")
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    await rowMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: /^Dismiss issue/ }))
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    await user.click(await issuesButton())
    expect(await screen.findByRole("menuitemradio", { name: new RegExp(`${m.issues_filter_with_issues()}\\s*1$`) })).toBeInTheDocument()
  })

  it("offers Show dismissed, lists the dismissed session among unrelated ones and restores it", async () => {
    library([fx("a", RED, { dismissed: true }), fx("b", RED), fx("c", ESP)])
    const { user, router } = renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(3))
    await user.click(await issuesButton())
    await user.click(await screen.findByRole("menuitemradio", { name: new RegExp(`^${m.issues_filter_dismissed()}`) }))
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(router.state.location.search).toMatchObject({ issues: "dismissed" })
    expect(main()).toMatchObject({ dismissedIssues: true })
    expect(rowText()[0]).toContain(m.issues_filter_dismissed())
    await rowMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: /^Restore issue/ }))
    // The restored session leaves the dismissed view without navigating away.
    await screen.findByText(m.issues_none())
    expect(screen.queryAllByRole("rowheader")).toHaveLength(0)
  })
})

describe("Sessions › nothing is cut at 500 or lost from Trashed (r3)", () => {
  const MANY = Array.from({ length: 501 }, (_, i) => fx(uuid(i + 1), RED, { lists: ["needs_target"], dismissed: true }))
  const count = { id: "needs-target", fingerprint: "fp-needs-target", kind: "needs-target", severity: "warning", count: 501, bytes: null, name: null, owner: { kind: "library" }, page: { kind: "sessions" }, dismissable: true }

  it("offers Restore on member 501 of a dismissed Library issue", async () => {
    library(MANY, undefined, (command) => (command === "library_issues" ? { issues: [], dismissed: [count], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] } : undefined))
    const { user } = renderAt(`/sessions?issues=dismissed&q=${uuid(501)}`)
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    await rowMenu(user)
    expect(await screen.findByRole("menuitem", { name: /^Restore issue/ })).toBeInTheDocument()
  })

  it("lists all 501 Pending work matches by walking the library's cursor", async () => {
    const all = Array.from({ length: 501 }, (_, i) => fx(uuid(i + 1), RED))
    const pending = (f: Fixture) => ({ session: summary(f), actions: [] })
    library(all, undefined, (command) => (command === "home_dashboard" ? { topLine: { needsTarget: 501, notInAnyProject: 0, needsCalibration: 0 }, newSessions: { needsTarget: all.map(pending), notInProject: [], unreviewed: [], readyToAdd: [] } } : undefined))
    renderAt("/sessions?pending=1")
    expect(await screen.findByText(new RegExp(m.sessions_light_count({ count: 501 })))).toBeInTheDocument()
    // The table is virtualised: the summary and the cursor walk prove all 501 were read.
    const table = sent.filter((q) => q.sort !== undefined)
    expect(table.some((q) => typeof q.after === "string")).toBe(true)
    expect(table.some((q) => "offset" in q || "every" in q)).toBe(false)
  })

  it("shows a Trashed session's frames with their last-observed metadata and trashing operations, and no other rig's", async () => {
    const frame = (id: string, session: string, operation: string) => ({
      asset: { id, relativePath: { encoding: "unix-bytes", payload: [], display: `Lights/${id}.fits` }, observed: { filter: "Ha", exposureSeconds: 300 }, lastObservedAt: "2026-09-12T22:00:00Z" },
      sessionId: session,
      episode: { assetId: id, storageOperationId: operation, sha256: "ab", trashedAt: "2026-10-01T10:00:00Z", putBackAt: null },
    })
    const frames = [frame("f1", "t", "op-clean-1"), frame("f2", "t", "op-clean-2"), frame("fe", "te", "op-esprit")]
    library([fx("t", RED, { trashedOnly: true }), fx("te", ESP, { trashedOnly: true })], undefined, (command, args) => {
      if (command !== "library_trashed_assets") return undefined
      const { sessionId } = args as { sessionId: string }
      return { rows: frames.filter((f) => f.sessionId === sessionId), next: null }
    })
    const { user } = renderAt(`/sessions?filter=trashed&rig=${RED.equipmentId}`)
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    await user.click(within(dataRows()[0] as HTMLElement).getAllByRole("button", { expanded: false }).find((b) => b.getAttribute("aria-haspopup") === null) as HTMLElement)
    expect(await screen.findByText("Lights/f1.fits")).toBeInTheDocument()
    expect(screen.getByText("Lights/f2.fits")).toBeInTheDocument()
    expect(screen.getByText("op-clean-1")).toBeInTheDocument()
    expect(screen.getByText("op-clean-2")).toBeInTheDocument()
    expect(screen.getByRole("columnheader", { name: new RegExp(m.sessions_trashed_observed()) })).toBeInTheDocument()
    // The session row's own filter and one per frame.
    expect(screen.getAllByText("Ha")).toHaveLength(3)
    expect(screen.queryByText("Lights/fe.fits")).toBeNull()
  })
})

describe("Sessions › stacked image warning (F-16)", () => {
  it("tells the user a stacked session is not a single light, and says nothing on a plain one", async () => {
    library([fx("plain", RED), fx("counted", RED, { stack: 90 }), fx("mastered", RED, { stack: "master" })])
    renderAt("/sessions")
    await waitFor(() => expect(dataRows()).toHaveLength(3))
    expect(screen.getAllByText(m.session_stack_warning({ count: 90 }), { exact: false })).toHaveLength(1)
    expect(screen.getAllByText(m.session_stack_warning_master(), { exact: false })).toHaveLength(1)
    expect(screen.getAllByText(/stacked image/)).toHaveLength(2)
  })
})
