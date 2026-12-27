/** targets tests, part 2 (split from targets.test.tsx). */
import { TEST_MS, M31, planWindow, snapshot, planReview, M33, renderAt } from "./__fixtures__/targets-test-setup"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import { DARKNESS_SUN_ANGLES } from "@/api/ipc"
import { formatCount } from "@/lib/format"
import { m } from "@/lib/i18n"
import { host as answers, candidate, EFFECTIVE, NIGHT, refuse, row, SITE, targetsPage } from "./__fixtures__/targets-host"

/** Serve the host over the mocked IPC. */
function host(...args: Parameters<typeof answers>) {
  const lib = answers(...args)
  mockIPC(lib.handler)
  return lib
}
afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Targets filter bar", () => {
  const ngc = (id: string, designation: string) => candidate(id, designation, { provenance: { source: "seed", dataset: "ngc" }, catalogues: [{ catalogue: "ngc", designation, number: 7000 }] })
  const NGC7000 = ngc("t-n7000", "NGC 7000")
  const M45 = candidate("t-m45", "M 45", { catalogues: [{ catalogue: "messier", designation: "M 45", number: 45 }] })
  const three = () => targetsPage([row(M31), row(NGC7000), row(M45)])
  type Sent = { text?: string | null; catalogues?: string[]; criteria?: { minAltitudeDeg: number; darkness: string } | null; favourite?: boolean | null }
  const sentQuery = (lib: ReturnType<typeof host>) => lib.sent("planning_target_rows").at(-1)?.args.query as Sent | undefined
  /** The library's answer to the bar's request: it filters before it pages, so the page holds only matches and `total` counts them all. */
  const library = (answer: (query: Sent) => ReturnType<typeof targetsPage>) => (args: Record<string, unknown>) => answer(args.query as Sent)
  const bar = async () => {
    const found = await screen.findByRole("group", { name: m.targets_filter_criteria() })
    return found.closest<HTMLElement>("[data-criteria-filter-bar]")!
  }
  const listed = async () => {
    const table = await screen.findByRole("table", { name: m.nav_targets() })
    await within(table).findAllByRole("rowheader")
    return within(table)
      .queryAllByRole("rowheader")
      .map((cell) => cell.textContent)
  }
  const count = (n: number) => m.filter_bar_matches({ count: n, n: formatCount(n) })

  it(
    "shows each filter control once, in the bar, with the count and no Clear while nothing is filtered",
    async () => {
      host({ planning_target_rows: () => three() })
      renderAt("/targets")
      const row_ = await bar()
      await within(row_).findByRole("button", { name: new RegExp(`^${m.filter_bar_presets()}`) })
      expect(screen.getAllByRole("searchbox")).toHaveLength(1)
      // J14 S1: the label names the field; a placeholder repeating it is explanation copy.
      expect(within(row_).getByRole("searchbox", { name: m.targets_filter_search_label() })).not.toHaveAttribute("placeholder")
      for (const name of [m.targets_catalogues(), m.domain_suitable_filters(), m.targets_favourite(), m.filter_bar_presets()])
        expect(screen.getAllByRole("button", { name: new RegExp(`^${name}`) }).filter((b) => b.getAttribute("aria-haspopup") !== null)).toHaveLength(1)
      for (const name of [m.criteria_min_altitude(), m.criteria_min_duration()]) expect(within(row_).getAllByRole("spinbutton", { name: new RegExp(name) })).toHaveLength(1)
      expect(within(row_).getByText(count(3))).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.filters_clear() })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "sends the search to the library and the catalogues, which finds a match past the first page, and counts every match",
    async () => {
      const user = userEvent.setup()
      // 1,001 rows: the only NGC 7000 is the last, past the 1,000-row page.
      const lib = host({
        planning_target_rows: library((q) => (q.text ? targetsPage([row(NGC7000)]) : targetsPage([row(M31)], { total: 1001 }))),
        targets_search: (args: Record<string, unknown>) => ({ results: args.text === "ngc7000" ? [{ target: NGC7000, source: "my_targets", inMyTargets: true, matchedAlias: null }] : [], simbad: { state: "off" } }),
      })
      renderAt("/targets")
      expect(await listed()).toEqual(["M 31"])
      await user.type(within(await bar()).getByRole("searchbox"), "ngc7000")
      const table = await screen.findByRole("table", { name: m.targets_caption_search({ query: "ngc7000" }) })
      expect(await within(table).findByText("NGC 7000")).toBeInTheDocument()
      expect(within(await bar()).getByText(count(1))).toBeInTheDocument()
      // The bar's search reads the library and the bundled catalogues; it asks for no online lookup.
      expect(lib.sent("targets_search")).toHaveLength(1)
      expect(lib.sent("targets_search")[0]?.args).toMatchObject({ text: "ngc7000" })
      await user.click(within(await bar()).getByRole("button", { name: m.filters_clear() }))
      await waitFor(async () => expect(await listed()).toEqual(["M 31"]))
      expect(sentQuery(lib)).toMatchObject({ text: null })
      expect(within(await bar()).getByText(count(1001))).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.filters_clear() })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "sends My targets' Catalogues to the library",
    async () => {
      const user = userEvent.setup()
      const lib = host({ planning_target_rows: library((q) => ((q.catalogues ?? []).includes("ngc") ? targetsPage([row(NGC7000)]) : three())) })
      renderAt("/targets")
      await listed()
      await user.click(within(await bar()).getByRole("button", { name: new RegExp(`^${m.targets_catalogues()}`) }))
      await user.click(await screen.findByRole("menuitemcheckbox", { name: "NGC" }))
      await user.keyboard("{Escape}")
      await waitFor(async () => expect(await listed()).toEqual(["NGC 7000"]))
      expect(sentQuery(lib)).toMatchObject({ show: "my_targets", catalogues: ["ngc"] })
      expect(within(await bar()).getByText(count(1))).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "narrows by Suitable filters and Favourite through the library's request",
    async () => {
      const user = userEvent.setup()
      const lib = host({ planning_target_rows: library((q) => ((q.favourite ?? null) === true ? targetsPage([row(M31)]) : three())) })
      renderAt("/targets")
      await listed()
      await user.click(within(await bar()).getByRole("button", { name: new RegExp(`^${m.domain_suitable_filters()}`) }))
      await user.click(await screen.findByRole("menuitemcheckbox", { name: "Ha" }))
      await user.keyboard("{Escape}")
      await waitFor(() => expect(sentQuery(lib)).toMatchObject({ suitableBands: ["Ha"] }))
      await user.click(within(await bar()).getByRole("button", { name: new RegExp(`^${m.targets_favourite()}`) }))
      await user.click(await screen.findByRole("menuitemradio", { name: m.targets_favourite_yes() }))
      await waitFor(async () => expect(await listed()).toEqual(["M 31"]))
      expect(within(await bar()).getByText(count(1))).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "keeps Suitable filters in the bar with no graded bands",
    async () => {
      host({ planning_target_rows: () => targetsPage([row(M31)], { bands: [] }) })
      renderAt("/targets")
      expect(within(await bar()).getByRole("button", { name: new RegExp(`^${m.domain_suitable_filters()}`) })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "starts the criteria at the stored ones and sends edits, the chosen darkness level too, to the library without saving",
    async () => {
      const user = userEvent.setup()
      // The library answers with the criteria it planned under: the 50° the caller sent, not the stored 30°.
      const echoed = (q: Sent) => (q.criteria ? { ...EFFECTIVE, values: { ...EFFECTIVE.values, ...q.criteria } } : EFFECTIVE)
      const lib = host({ planning_target_rows: library((q) => (q.criteria?.minAltitudeDeg === 50 ? targetsPage([row(M31), row(NGC7000)], { criteria: echoed(q) as never }) : three())) })
      renderAt("/targets")
      await listed()
      const altitude = within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })
      expect(altitude).toHaveValue(30)
      await user.clear(altitude)
      await user.type(altitude, "50")
      await waitFor(async () => expect(await listed()).toEqual(["M 31", "NGC 7000"]))
      expect(within(await bar()).getByText(count(2))).toBeInTheDocument()
      // The filtered response must not become the baseline: the field stays edited, Clear filters stays and the request keeps its criteria.
      expect(altitude).toHaveValue(50)
      expect(within(await bar()).getByRole("button", { name: m.filters_clear() })).toBeInTheDocument()
      expect(sentQuery(lib)?.criteria).toEqual({ ...EFFECTIVE.values, minAltitudeDeg: 50 })
      await user.click(within(await bar()).getByRole("combobox", { name: new RegExp(m.criteria_darkness()) }))
      await user.click(await screen.findByRole("option", { name: m.criteria_darkness_civil({ angle: DARKNESS_SUN_ANGLES.civil }) }))
      await waitFor(() => expect(sentQuery(lib)?.criteria).toEqual({ ...EFFECTIVE.values, minAltitudeDeg: 50, darkness: "civil" }))
      expect(lib.sent("planning_save_library_criteria")).toEqual([])
      // Out of range is marked invalid with no message, and the request carries no criteria.
      await user.clear(altitude)
      await user.type(altitude, "95")
      await waitFor(() => expect(altitude).toHaveAttribute("aria-invalid", "true"))
      await waitFor(() => expect(sentQuery(lib)?.criteria).toBeNull())
    },
    TEST_MS,
  )

  it(
    "starts the criteria at the list's stored ones when opened from a Project",
    async () => {
      const project = { ...EFFECTIVE, values: { ...EFFECTIVE.values, minAltitudeDeg: 45, darkness: "nautical", minDurationMinutes: 90 } } as const
      const lib = host({ planning_target_rows: () => targetsPage([row(M31)], { criteria: project }) })
      renderAt("/targets?project=prj_cygnus")
      const altitude = within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })
      await waitFor(() => expect(altitude).toHaveValue(45))
      expect(within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_duration()) })).toHaveValue(90)
      expect(sentQuery(lib)).toMatchObject({ projectId: "prj_cygnus", criteria: null })
    },
    TEST_MS,
  )

  it(
    "starts the criteria at the library's while no site plans the list",
    async () => {
      const library = { ...EFFECTIVE, values: { ...EFFECTIVE.values, minAltitudeDeg: 25, darkness: "nautical", minDurationMinutes: 45 } } as const
      host({ planning_target_rows: () => targetsPage([row(M31)], { basis: null, planningUnavailable: "no_site", criteria: library }) })
      renderAt("/targets")
      const altitude = within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })
      await waitFor(() => expect(altitude).toHaveValue(25))
    },
    TEST_MS,
  )

  const cell = async (band: string, field: string) => within(await bar()).getByRole("spinbutton", { name: m.moon_limits_cell({ band, field }) })
  const SEPARATION = () => m.tonight_curve_separation()
  const WIDTH = () => m.tonight_curve_width()

  it(
    "starts the criteria at the library's when an online lookup is opened directly",
    async () => {
      const lib = host({ targets_search: () => ({ results: [], simbad: { state: "off" } }) })
      renderAt("/targets?q=m%2033&lookup=1")
      await waitFor(async () => expect(await cell("Ha", SEPARATION())).toHaveValue(60))
      expect(within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })).toHaveValue(30)
      expect(lib.sent("planning_target_rows")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "starts the criteria at the Project's effective ones when an online lookup is opened directly under a Project",
    async () => {
      const project = { ...EFFECTIVE, values: { ...EFFECTIVE.values, minAltitudeDeg: 45, moon: { ...EFFECTIVE.values.moon, SII: { distanceDeg: 75, widthDays: 9 } } } }
      const lib = host({
        targets_search: () => ({ results: [], simbad: { state: "off" } }),
        project_plan_criteria: () => ({ projectId: "prj_cygnus", override: {}, revision: 1, effective: { ...project, libraryRevision: 1, projectId: "prj_cygnus", overrideRevision: 1 } }),
      })
      renderAt("/targets?project=prj_cygnus&q=m%2033&lookup=1")
      await waitFor(async () => expect(await cell("SII", SEPARATION())).toHaveValue(75))
      expect(within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })).toHaveValue(45)
      expect(lib.sent("planning_target_rows")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "shows each band's Moon curve in the bar from the stored criteria, with no flat Moon choice",
    async () => {
      host({ planning_target_rows: () => three() })
      renderAt("/targets")
      await listed()
      expect(await cell("L", SEPARATION())).toHaveValue(120)
      expect(await cell("L", WIDTH())).toHaveValue(14)
      expect(await cell("Ha", SEPARATION())).toHaveValue(60)
      expect(await cell("OIII", WIDTH())).toHaveValue(10)
      expect(within(await bar()).queryByRole("combobox", { name: new RegExp(m.criteria_moon()) })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "starts each band's curve at the Project's effective one when opened from a Project",
    async () => {
      const project = { ...EFFECTIVE, values: { ...EFFECTIVE.values, moon: { ...EFFECTIVE.values.moon, SII: { distanceDeg: 75, widthDays: 9 } } } } as const
      host({ planning_target_rows: () => targetsPage([row(M31)], { criteria: project }) })
      renderAt("/targets?project=prj_cygnus")
      await waitFor(async () => expect(await cell("SII", SEPARATION())).toHaveValue(75))
      expect(await cell("SII", WIDTH())).toHaveValue(9)
      expect(await cell("L", SEPARATION())).toHaveValue(120)
    },
    TEST_MS,
  )

  it(
    "sends the Project's own curves with an altitude edit made from a Project",
    async () => {
      const user = userEvent.setup()
      const project = { ...EFFECTIVE, values: { ...EFFECTIVE.values, moon: { ...EFFECTIVE.values.moon, SII: { distanceDeg: 75, widthDays: 9 } } } } as const
      const lib = host({ planning_target_rows: library((q) => targetsPage([row(M31)], { criteria: (q.criteria ? { ...EFFECTIVE, values: q.criteria } : project) as never })) })
      renderAt("/targets?project=prj_cygnus")
      const altitude = within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })
      await user.clear(altitude)
      await user.type(altitude, "50")
      await waitFor(() => expect(sentQuery(lib)?.criteria).toEqual({ ...project.values, minAltitudeDeg: 50 }))
      expect(lib.sent("planning_save_library_criteria")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "drops the edits and starts at the library's criteria when the Project is cleared",
    async () => {
      const user = userEvent.setup()
      const project = { ...EFFECTIVE, values: { ...EFFECTIVE.values, moon: { ...EFFECTIVE.values.moon, SII: { distanceDeg: 75, widthDays: 9 } } } } as const
      const lib = host({ planning_target_rows: library((q) => targetsPage([row(M31)], { criteria: (q.criteria ? { ...EFFECTIVE, values: q.criteria } : (q as { projectId?: string | null }).projectId ? project : EFFECTIVE) as never })) })
      const { history } = renderAt("/targets?project=prj_cygnus")
      const altitude = within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })
      await waitFor(async () => expect(await cell("SII", SEPARATION())).toHaveValue(75))
      await user.clear(altitude)
      await user.type(altitude, "50")
      await waitFor(() => expect(sentQuery(lib)?.criteria).toEqual({ ...project.values, minAltitudeDeg: 50 }))
      await user.click(within(await bar()).getByRole("button", { name: m.targets_clear_project() }))
      await waitFor(() => expect(history.location.search).not.toContain("project"))
      await waitFor(async () => expect(await cell("SII", SEPARATION())).toHaveValue(60))
      expect(within(await bar()).getByRole("spinbutton", { name: new RegExp(m.criteria_min_altitude()) })).toHaveValue(30)
      await waitFor(() => expect(sentQuery(lib)?.criteria).toBeNull())
    },
    TEST_MS,
  )

  it(
    "sends an edited band's whole curve to the library without saving, marks an invalid cell, and restores the start on Clear filters",
    async () => {
      const user = userEvent.setup()
      const lib = host({ planning_target_rows: () => three() })
      renderAt("/targets")
      await listed()
      const separation = await cell("OIII", SEPARATION())
      await user.clear(separation)
      await user.type(separation, "90")
      // The edited band keeps its width; every other band is as the page planned it.
      await waitFor(() => expect(sentQuery(lib)?.criteria).toEqual({ ...EFFECTIVE.values, moon: { ...EFFECTIVE.values.moon, OIII: { distanceDeg: 90, widthDays: 10 } } }))
      expect(lib.sent("planning_save_library_criteria")).toEqual([])
      // Out of range is marked invalid with no message, and the request carries no criteria.
      await user.clear(separation)
      await user.type(separation, "200")
      await waitFor(() => expect(separation).toHaveAttribute("aria-invalid", "true"))
      await waitFor(() => expect(sentQuery(lib)?.criteria).toBeNull())
      await user.click(within(await bar()).getByRole("button", { name: m.filters_clear() }))
      await waitFor(async () => expect(await cell("OIII", SEPARATION())).toHaveValue(110))
      await waitFor(() => expect(sentQuery(lib)?.criteria).toBeNull())
    },
    TEST_MS,
  )

  it(
    "says when the filters match nothing, with one Clear filters, in the bar",
    async () => {
      const user = userEvent.setup()
      host({ planning_target_rows: library((q) => (q.text ? targetsPage([]) : three())) })
      renderAt("/targets")
      await listed()
      await user.type(within(await bar()).getByRole("searchbox"), "z")
      // One character is below the catalogue search's minimum, so the list itself says nothing matched.
      expect(await screen.findByText(m.targets_none_suitable())).toBeInTheDocument()
      expect(within(await bar()).getByText(count(0))).toBeInTheDocument()
      const clears = screen.getAllByRole("button", { name: m.filters_clear() })
      expect(clears).toHaveLength(1)
      expect(await bar()).toContainElement(clears[0]!)
      await user.click(clears[0]!)
      await waitFor(async () => expect(await listed()).toEqual(["M 31", "NGC 7000", "M 45"]))
    },
    TEST_MS,
  )

  it(
    "keeps the same filters in the Planned view, but no Favourite filter, and Clear Project in the bar, not the table toolbar",
    async () => {
      host({ planning_target_rows: () => three(), planning_review_plan_calendar_export: () => planReview([], []) })
      renderAt("/targets?view=planned&project=prj_cygnus")
      const row_ = await bar()
      await within(row_).findByRole("button", { name: new RegExp(`^${m.filter_bar_presets()}`) })
      for (const name of [m.targets_catalogues(), m.domain_suitable_filters(), m.filter_bar_presets()])
        expect(within(row_).getByRole("button", { name: new RegExp(`^${name}`) })).toBeInTheDocument()
      // PLAN-TGT-FR-18: the Planned view has no Favourite filter.
      expect(within(row_).queryByRole("button", { name: /^Favourite/ })).toBeNull()
      expect(screen.getAllByRole("button", { name: m.targets_clear_project() })).toHaveLength(1)
      expect(within(row_).getByRole("button", { name: m.targets_clear_project() })).toBeInTheDocument()
    },
    TEST_MS,
  )
  it(
    "scopes the Planned week to the Project with each Target's goal gaps, and Clear Project lists the whole plan again",
    async () => {
      const user = userEvent.setup()
      const review = planReview(
        [
          { targetId: M31.id, designation: "M 31" },
          { targetId: NGC7000.id, designation: "NGC 7000" },
        ],
        [
          snapshot(M31.id, "M 31", [planWindow(M31.id, NIGHT, "2026-10-29T20:00:00Z", "2026-10-30T01:00:00Z")]),
          snapshot(NGC7000.id, "NGC 7000", [planWindow(NGC7000.id, NIGHT, "2026-10-29T19:00:00Z", "2026-10-29T23:00:00Z")]),
        ],
      )
      const unmet = { goal: { id: "g" }, inProject: null, captured: null, remaining: null, met: false }
      const lib = host({
        // The library scopes the rows to the Project's subjects.
        planning_target_rows: (args) => ((args.query as { projectId?: string | null }).projectId ? targetsPage([row(NGC7000)]) : three()),
        planning_review_plan_calendar_export: () => review,
        planning_project_windows: () => ({
          projectId: "prj_cygnus",
          projectName: "NGC 7000 HOO",
          revision: 1,
          site: SITE,
          timeZone: "Europe/Amsterdam",
          unavailableReason: null,
          subjects: [{ subjectId: "s-1", targetId: NGC7000.id, designation: "NGC 7000", name: null, mosaic: false, gaps: [unmet, { ...unmet, goal: { id: "g2" } }], panels: [], windows: null }],
          planner: null,
        }),
      })
      renderAt("/targets?view=planned&project=prj_cygnus")
      expect(await screen.findByText("NGC 7000 HOO subjects")).toBeInTheDocument()
      const calendar = await screen.findByRole("table", { name: "Planned windows" })
      expect(await within(calendar).findByText("NGC 7000")).toBeInTheDocument()
      expect(within(calendar).getByText("2 short")).toBeInTheDocument()
      expect(within(calendar).queryByText("M 31")).toBeNull()
      expect(within(await bar()).getByText("1 match")).toBeInTheDocument()
      expect(lib.sent("planning_project_windows")[0]?.args.query).toMatchObject({ projectId: "prj_cygnus", siteId: SITE.id, firstNight: NIGHT })
      await user.click(within(await bar()).getByRole("button", { name: "Clear Project" }))
      const whole = await screen.findByRole("table", { name: "Planned windows" })
      expect(await within(whole).findByText("M 31")).toBeInTheDocument()
      expect(within(whole).getByText("NGC 7000")).toBeInTheDocument()
      expect(within(whole).queryByText("2 short")).toBeNull()
    },
    TEST_MS,
  )
  it(
    "says no Targets match, rather than nothing planned, when only other Targets have a planned window",
    async () => {
      const review = planReview([{ targetId: M31.id, designation: "M 31" }], [snapshot(M31.id, "M 31", [planWindow(M31.id, NIGHT, "2026-10-29T20:00:00Z", "2026-10-30T01:00:00Z")])])
      host({
        planning_target_rows: () => targetsPage([row(NGC7000)]),
        planning_review_plan_calendar_export: () => review,
        planning_project_windows: () => ({ projectId: "prj_cygnus", projectName: "NGC 7000 HOO", revision: 1, site: SITE, timeZone: "Europe/Amsterdam", unavailableReason: null, subjects: [], planner: null }),
      })
      renderAt("/targets?view=planned&project=prj_cygnus")
      expect(await screen.findByText(m.targets_none_suitable())).toBeInTheDocument()
      expect(screen.queryByText("Nothing planned")).toBeNull()
      expect(screen.queryByText("M 31")).toBeNull()
    },
    TEST_MS,
  )
  it(
    "says Loading while the plan is read, not that nothing is planned",
    async () => {
      host({ planning_target_rows: () => three(), planning_review_plan_calendar_export: () => new Promise(() => {}) })
      renderAt("/targets?view=planned")
      expect(await screen.findByText("Loading")).toBeInTheDocument()
      expect(screen.queryByText("Nothing planned")).toBeNull()
    },
    TEST_MS,
  )
  it(
    "keeps a Planned window past row 1,000 when a broad search matches more than a page of Targets",
    async () => {
      const candidates = Array.from({ length: 1001 }, (_, i) => candidate(`t-${i + 1}`, `NGC ${i + 1}`))
      const all = candidates.map((c) => row(c))
      const last = candidates[1000]!
      const review = planReview([{ targetId: last.id, designation: last.designation }], [snapshot(last.id, last.designation, [planWindow(last.id, "2026-10-29", "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])])
      host({
        // The library pages what it matches; no limit means every match.
        planning_target_rows: (args) => {
          const limit = (args.query as { limit?: number | null }).limit
          return targetsPage(limit == null ? all : all.slice(0, limit), { total: all.length })
        },
        planning_review_plan_calendar_export: () => review,
      })
      renderAt("/targets?view=planned&q=NGC")
      const table = await screen.findByRole("table", { name: m.targets_planned_windows() })
      expect(within(table).getByText("NGC 1001")).toBeInTheDocument()
    },
    TEST_MS,
  )
})

describe("Targets row: Why this guidance and Add to Plan", () => {
  const curve = (distanceDeg: number, widthDays: number) => ({ distanceDeg, widthDays })
  const moonAvoidance = { L: curve(120, 14), R: curve(120, 14), G: curve(120, 14), B: curve(120, 14), Ha: curve(60, 7), SII: curve(60, 7), OIII: curve(50, 7) }

  it(
    "opens Why this guidance from the row without activating it, shows the band's threshold and dismisses it",
    async () => {
      const user = userEvent.setup()
      host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_library_criteria: () => ({ revision: 1, criteria: { minAltitudeDeg: 30, darkness: "astronomical", minDurationMinutes: 60, moon: moonAvoidance } }),
      })
      const { history } = renderAt("/targets")
      const table = await screen.findByRole("table")
      await user.click(await within(table).findByRole("button", { name: "Why this guidance" }))
      expect(await screen.findByText("Moon ≥ 60° at full · 7 d")).toBeInTheDocument()
      expect(history.location.pathname).toBe("/targets")
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByText("Moon ≥ 60° at full · 7 d")).toBeNull())
      expect(history.location.pathname).toBe("/targets")
    },
    TEST_MS,
  )

  it(
    "under a Project, explains the Project's effective curve, not the library's",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)], { criteria: { ...EFFECTIVE, values: { ...EFFECTIVE.values, moon: { ...moonAvoidance, Ha: curve(177, 3) } } } as never }),
      })
      renderAt("/targets?project=p-1")
      const table = await screen.findByRole("table")
      await user.click(await within(table).findByRole("button", { name: "Why this guidance" }))
      expect(await screen.findByText("Moon ≥ 177° at full · 3 d")).toBeInTheDocument()
      expect(screen.queryByText("Moon ≥ 60° at full · 7 d")).toBeNull()
      expect(lib.sent("project_plan_criteria")[0]?.args).toEqual({ projectId: "p-1" })
    },
    TEST_MS,
  )

  it(
    "explains the curve the rows were graded under after a band edit, not the saved one",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: (args: Record<string, unknown>) => {
          const sent = (args.query as { criteria?: typeof EFFECTIVE.values | null }).criteria
          return targetsPage([row(M31)], { criteria: (sent ? { ...EFFECTIVE, values: sent } : EFFECTIVE) as never })
        },
      })
      renderAt("/targets")
      const table = await screen.findByRole("table")
      await within(table).findByRole("button", { name: "Why this guidance" })
      const group = (await screen.findByRole("group", { name: m.targets_filter_criteria() })).closest<HTMLElement>("[data-criteria-filter-bar]")!
      const ha = within(group).getByRole("spinbutton", { name: m.moon_limits_cell({ band: "Ha", field: m.tonight_curve_separation() }) })
      await user.clear(ha)
      await user.type(ha, "95")
      await waitFor(() => expect((lib.sent("planning_target_rows").at(-1)?.args.query as { criteria?: { moon: { Ha: { distanceDeg: number } } } | null }).criteria?.moon.Ha.distanceDeg).toBe(95))
      await user.click(await within(await screen.findByRole("table")).findByRole("button", { name: "Why this guidance" }))
      expect(await screen.findByText(/Moon ≥ 95° at full/)).toBeInTheDocument()
      expect(screen.queryByText(/Moon ≥ 60° at full/)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "saves an unsaved catalogue row without starring it, plans it, and lists it in Planned",
    async () => {
      const user = userEvent.setup()
      const events: string[] = []
      const written: string[] = []
      let starred = false
      const lib = host({
        planning_target_rows: () => targetsPage([row(M33, { saved: false, favourite: false, inMyTargets: false })], { total: 1 }),
        planning_plan: () => ({ targets: [...written], revision: 3 + written.length, updatedAt: null }),
        library_save_target: () => {
          events.push("save")
          return { candidate: { ...M33, id: "t-m33-saved" }, decisionRevision: 1 }
        },
        targets_search_result_action: () => {
          starred = true
          return { action: "added", target: { candidate: { ...M33, id: "t-m33-saved" }, decisionRevision: 1 } }
        },
        targets_set_favourite: (args) => {
          events.push(`favourite:${String(args.favourite)}`)
          starred = args.favourite as boolean
          return starred
        },
        planning_set_planned: (args) => {
          events.push("plan")
          written.push(args.targetId as string)
          return { targets: [...written], revision: 4, updatedAt: null }
        },
        planning_review_plan_calendar_export: () =>
          planReview(
            written.map((targetId) => ({ targetId, designation: "M 33" })),
            written.map((targetId) => snapshot(targetId, "M 33", [planWindow(targetId, NIGHT, "2026-10-29T21:00:00Z", "2026-10-30T02:00:00Z")])),
          ),
      })
      renderAt("/targets")
      const table = await screen.findByRole("table")
      const target = await within(table).findByRole("row", { name: /M 33/ })
      await waitFor(() => expect(lib.sent("planning_plan")).toHaveLength(1))
      // The plan read settles before the menu opens, so Add is enabled.
      await act(async () => {
        await new Promise((r) => setTimeout(r, 200))
      })
      fireEvent.contextMenu(within(target).getByRole("rowheader"))
      const add = await screen.findByRole("menuitem", { name: "Add to Plan" })
      expect(add).not.toHaveAttribute("aria-disabled", "true")
      await user.click(add)
      await waitFor(() => expect(lib.sent("planning_set_planned")).toHaveLength(1))
      expect(events).toEqual(["save", "plan"])
      expect(starred).toBe(false)
      expect(lib.sent("planning_set_planned")[0]?.args).toEqual({ targetId: "t-m33-saved", planned: true, expectedRevision: 3 })
      // Open Planned: the saved Target is listed for the selected night.
      await user.click(await screen.findByRole("tab", { name: new RegExp(`^${m.targets_view_planned()}`) }))
      const calendar = await waitFor(() => {
        const found = document.querySelector<HTMLElement>("[data-night-week]")
        expect(found).not.toBeNull()
        return found!
      })
      const nights = [...calendar.querySelectorAll<HTMLElement>("[data-week-night]")]
      expect(nights[0]!.textContent).toContain("M 33")
    },
    TEST_MS,
  )

  it(
    "leaves the row unstarred when the plan write is refused after the save",
    async () => {
      const user = userEvent.setup()
      let starred = false
      const lib = host({
        planning_target_rows: () => targetsPage([row(M33, { saved: false, favourite: false, inMyTargets: false })], { total: 1 }),
        planning_plan: () => ({ targets: [], revision: 3, updatedAt: null }),
        library_save_target: () => ({ candidate: { ...M33, id: "t-m33-saved" }, decisionRevision: 1 }),
        targets_search_result_action: () => {
          starred = true
          return { action: "added", target: { candidate: { ...M33, id: "t-m33-saved" }, decisionRevision: 1 } }
        },
        targets_set_favourite: (args) => {
          starred = args.favourite as boolean
          return starred
        },
        planning_set_planned: () => refuse("conflict"),
      })
      renderAt("/targets")
      const table = await screen.findByRole("table")
      const target = await within(table).findByRole("row", { name: /M 33/ })
      await waitFor(() => expect(lib.sent("planning_plan")).toHaveLength(1))
      await act(async () => {
        await new Promise((r) => setTimeout(r, 200))
      })
      fireEvent.contextMenu(within(target).getByRole("rowheader"))
      await user.click(await screen.findByRole("menuitem", { name: "Add to Plan" }))
      await waitFor(() => expect(lib.sent("planning_set_planned")).toHaveLength(1))
      await waitFor(() => expect(lib.sent("library_save_target")).toHaveLength(1))
      expect(lib.sent("library_save_target")[0]?.args.target).toEqual({ source: "seed", id: "t-m33" })
      expect(lib.sent("targets_search_result_action")).toEqual([])
      expect(lib.sent("targets_set_favourite")).toEqual([])
      expect(starred).toBe(false)
    },
    TEST_MS,
  )

  it(
    "retries only the plan write after the save succeeded and the plan write failed",
    async () => {
      const user = userEvent.setup()
      let plans = 0
      const lib = host({
        planning_target_rows: () => targetsPage([row(M33, { saved: false, favourite: false, inMyTargets: false })], { total: 1 }),
        planning_plan: () => ({ targets: [], revision: 3, updatedAt: null }),
        library_save_target: () => ({ candidate: { ...M33, id: "t-m33-saved" }, decisionRevision: 1 }),
        planning_set_planned: () => {
          plans += 1
          if (plans === 1) refuse("provider_unavailable")
          return { targets: ["t-m33-saved"], revision: 4, updatedAt: null }
        },
      })
      renderAt("/targets")
      const table = await screen.findByRole("table")
      const target = await within(table).findByRole("row", { name: /M 33/ })
      await waitFor(() => expect(lib.sent("planning_plan")).toHaveLength(1))
      await act(async () => {
        await new Promise((r) => setTimeout(r, 200))
      })
      fireEvent.contextMenu(within(target).getByRole("rowheader"))
      await user.click(await screen.findByRole("menuitem", { name: "Add to Plan" }))
      await user.click(await screen.findByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(lib.sent("planning_set_planned")).toHaveLength(2))
      expect(lib.sent("library_save_target")).toHaveLength(1)
      expect(lib.sent("planning_set_planned")[1]?.args.targetId).toBe("t-m33-saved")
    },
    TEST_MS,
  )

  it(
    "does not write the plan when saving the catalogue row fails",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M33, { saved: false, favourite: false, inMyTargets: false })], { total: 1 }),
        planning_plan: () => ({ targets: [], revision: 3, updatedAt: null }),
        library_save_target: () => refuse("unavailable"),
      })
      renderAt("/targets")
      const table = await screen.findByRole("table")
      const target = await within(table).findByRole("row", { name: /M 33/ })
      await waitFor(() => expect(lib.sent("planning_plan")).toHaveLength(1))
      // The plan read settles before the menu opens, so Add is enabled.
      await act(async () => {
        await new Promise((r) => setTimeout(r, 200))
      })
      fireEvent.contextMenu(within(target).getByRole("rowheader"))
      const add = await screen.findByRole("menuitem", { name: "Add to Plan" })
      expect(add).not.toHaveAttribute("aria-disabled", "true")
      await user.click(add)
      await waitFor(() => expect(lib.sent("library_save_target")).toHaveLength(1))
      expect(lib.sent("planning_set_planned")).toEqual([])
    },
    TEST_MS,
  )
})
