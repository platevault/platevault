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
import type { SessionBrowse, SessionBrowseQuery, SessionRig, SessionSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { routeSearch, stringifySearch } from "@/lib/route-contract"
import { SessionsPage } from "./sessions-page"

const RED: SessionRig = { equipmentId: "rig-redcat", name: "RedCat 51" }
const ESP: SessionRig = { equipmentId: "rig-esprit", name: "Esprit 100" }
/** Every saved rig, in the library's name order. */
const SAVED = [ESP, RED]

const STATUS_KEYS = ["needs_review", "needs_target", "not_in_any_project", "needs_calibration", "trashed"] as const
type Status = (typeof STATUS_KEYS)[number]

/** One session of the mock library: its confirmed rig (null: No rig), the Status lists it belongs to and whether it holds an issue. */
interface Fixture {
  id: string
  night: string
  rig: SessionRig | null
  lists?: Status[]
  trashedOnly?: boolean
  issued?: boolean
}

const keyOf = (f: Fixture) => `capture-v1|type=light|night=${f.night}@date-loc-noon|filter=Ha|exposure_s=300|id=${f.id}`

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
  const issued = (f: Fixture) => !query.withIssues || f.issued === true
  const inStatus = (f: Fixture, status: SessionBrowseQuery["status"]) => (status === "trashed" ? f.trashedOnly === true || (f.lists ?? []).includes("trashed") : f.trashedOnly !== true && (!status || (f.lists ?? []).includes(status)))
  const count = (status: SessionBrowseQuery["status"]) => fixtures.filter((f) => inStatus(f, status) && rigged(f) && found(f) && issued(f)).length
  const selected = fixtures.filter((f) => inStatus(f, query.status))
  const matched = selected.filter((f) => rigged(f) && found(f) && issued(f))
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
  const inScope = (f: Fixture) => found(f) && issued(f)
  const rigCount = (rig: SessionRig | null) => selected.filter((f) => inScope(f) && (rig ? f.rig?.equipmentId === rig.equipmentId : f.rig === null)).length
  return {
    rows: ordered.slice(query.offset, query.offset + query.limit).map(summary),
    total: ordered.length,
    groups,
    facets: {
      status: { all: count(null), needsReview: count("needs_review"), needsTarget: count("needs_target"), notInAnyProject: count("not_in_any_project"), needsCalibration: count("needs_calibration"), trashed: count("trashed") },
      rig: [...SAVED.map((r) => ({ equipmentId: r.equipmentId, name: r.name, count: rigCount(r) })), { equipmentId: null, name: null, count: rigCount(null) }],
      withIssues: selected.filter((f) => rigged(f) && found(f) && f.issued === true).length,
    },
  }
}

const sent: SessionBrowseQuery[] = []
/** The last read the table itself sent: the member reads behind the row issues carry no sort. */
const main = () => sent.filter((q) => q.sort !== undefined).at(-1)

/** The mock library over `fixtures`; `reply` overrides what a browse read answers (a test that wants a response of its own). */
function library(fixtures: Fixture[], reply?: (query: SessionBrowseQuery) => SessionBrowse) {
  sent.length = 0
  mockIPC((command, args) => {
    if (command === "plugin:event|listen") return 1
    if (command === "library_sessions_browse") {
      const { query } = args as { query: SessionBrowseQuery }
      sent.push(query)
      return reply ? reply(query) : browseOf(fixtures, query)
    }
    if (command === "library_trashed_assets") return []
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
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
    expect(main()).toMatchObject({ rig: { equipmentIds: ["rig-redcat"], includeNoRig: false } })
    expect(router.state.location.searchStr).toBe("?rig=rig-redcat")
    // The facet keeps counting each rig, not the union; the menu stays open for the second pick.
    await user.click(await rigOption("Esprit 100", 3))
    await waitFor(() => expect(dataRows()).toHaveLength(10))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["rig-redcat", "rig-esprit"], includeNoRig: false } })
    expect(router.state.location.searchStr).toBe("?rig=rig-redcat&rig=rig-esprit")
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
    const { user } = renderAt("/sessions?filter=needs-calibration&rig=rig-redcat")
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ status: "needs_calibration", rig: { equipmentIds: ["rig-redcat"] } })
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
    renderAt("/sessions?issues=with-issues&rig=rig-redcat")
    await waitFor(() => expect(dataRows()).toHaveLength(1))
    expect(main()).toMatchObject({ withIssues: true, rig: { equipmentIds: ["rig-redcat"] } })
  })

  it("keeps ?rig= across a reload and drops an id that names no saved rig from the URL (EQB-AC-06)", async () => {
    library(TWELVE)
    const { router } = renderAt("/sessions?rig=rig-redcat&rig=gone&rig=none")
    await waitFor(() => expect(router.state.location.searchStr).toBe("?rig=rig-redcat&rig=none"))
    await waitFor(() => expect(dataRows()).toHaveLength(9))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["rig-redcat"], includeNoRig: true } })
  })

  it("shows every row the library returns and narrows none itself (EQB-FR-03)", async () => {
    // The answer ignores the search: the page still lists both rows, and sends the text.
    library([], () => ({ rows: [summary(fx("one", RED)), summary(fx("two", ESP))], total: 2, groups: [], facets: { status: { all: 2, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0 }, rig: [{ equipmentId: "rig-redcat", name: "RedCat 51", count: 2 }, { equipmentId: "rig-esprit", name: "Esprit 100", count: 0 }], withIssues: 0 } }))
    renderAt("/sessions?q=zzz&rig=rig-redcat")
    await waitFor(() => expect(dataRows()).toHaveLength(2))
    expect(main()).toMatchObject({ search: "zzz", rig: { equipmentIds: ["rig-redcat"] } })
  })

  it("asks the library for a rig's sessions, first page, and shows what it returns (EQB-AC-03)", async () => {
    library([], () => ({ rows: Array.from({ length: 12 }, (_, i) => summary(fx(`esp-${i}`, ESP))), total: 40, groups: [], facets: { status: { all: 40, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0 }, rig: [{ equipmentId: "rig-esprit", name: "Esprit 100", count: 40 }], withIssues: 0 } }))
    renderAt("/sessions?rig=rig-esprit")
    await waitFor(() => expect(dataRows()).toHaveLength(12))
    expect(main()).toMatchObject({ rig: { equipmentIds: ["rig-esprit"] }, offset: 0, limit: 500 })
  })
})

describe("Sessions › Status counts (EQB-AC-23)", () => {
  // L1 and L2 hold Live frames; T holds Trashed frames only.
  const RIGGED = [fx("l1", RED), fx("l2", RED), fx("t", RED, { trashedOnly: true })]

  it("reads each Status count as the library answers it, over its own members, whatever is selected", async () => {
    library(RIGGED)
    const { user } = renderAt("/sessions?rig=rig-redcat")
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
    library([], () => ({ rows: [summary(fx("z", RED)), summary(fx("a", ESP))], total: 2, groups: [], facets: { status: { all: 2, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0 }, rig: [], withIssues: 0 } }))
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
        { key: "rig-esprit", count: 1 },
        { key: "rig-redcat", count: 600 },
        { key: null, count: 19 },
      ],
      facets: { status: { all: 620, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0 }, rig: [], withIssues: 0 },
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
    const renamed = { equipmentId: "rig-redcat", name: "RedCat 51 v2" }
    library([], () => ({
      rows: [summary(fx("r", renamed))],
      total: 1,
      groups: [{ key: "rig-redcat", count: 1 }],
      facets: { status: { all: 1, needsReview: 0, needsTarget: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0 }, rig: [{ equipmentId: "rig-redcat", name: "RedCat 51 v2", count: 1 }], withIssues: 0 },
    }))
    const { user } = renderAt("/sessions?group=rig")
    const table = await screen.findByRole("table")
    expect(await within(table).findByText(m.sessions_group_rig_count({ rig: "RedCat 51 v2", count: 1 }))).toBeInTheDocument()
    expect(within(table).getAllByText("RedCat 51 v2").length).toBeGreaterThan(0)
    await user.click(await rigButton())
    expect(await rigOption("RedCat 51 v2", 1)).toBeInTheDocument()
  })
})
