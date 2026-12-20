/**
 * The Targets list over a mocked library host: what the user sees without
 * criteria or a planning site, the library's own values in the rows (the
 * graded band strip, the altitude sparkline, the darkness window and the
 * Moon), Suitable filters' clear-time order, and what a search result's
 * click sends when it opens, adds or fails.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { gradeStripLabel } from "@/components/domain/grade-badges"
import { pickPlanningSite, usePlanningSite } from "@/components/domain/planning-site"
import { siteTime, siteTimeRange } from "@/components/domain/sky-lines"
import { formatCount, formatNight } from "@/lib/format"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { candidate, DARKNESS, EFFECTIVE, host as answers, NIGHT, refuse, row, SITE, targetDetail, targetsPage } from "./__fixtures__/targets-host"
import { TargetPage } from "./target"
import { TargetsPage } from "./targets"

const TEST_MS = 30_000

/** Serve the Targets host over the mocked IPC. */
function host(...args: Parameters<typeof answers>) {
  const lib = answers(...args)
  mockIPC(lib.handler)
  return lib
}
const M31 = candidate("t-m31", "M 31", { commonName: "Andromeda Galaxy" })

function planWindow(targetId: string, night: string, startUtc: string, endUtc: string) {
  return { key: `${targetId}-${startUtc}`, startUtc, endUtc, startLocal: startUtc, endLocal: endUtc, timeZone: "Europe/Amsterdam", durationMinutes: 290, night, siteName: "Backyard", peakAltitudeDeg: 71.4 }
}
function snapshot(targetId: string, designation: string, windows: ReturnType<typeof planWindow>[]) {
  return { targetId, targetRevision: 1, designation, site: SITE, timeZone: "Europe/Amsterdam", firstNight: NIGHT, lastNight: "2026-11-04", criteria: EFFECTIVE, windows, moonLimits: [] }
}
function planReview(planned: { targetId: string; designation: string }[], snapshots: ReturnType<typeof snapshot>[]) {
  const nights = Array.from({ length: 7 }, (_, i) => ({ night: new Date(Date.parse(`${NIGHT}T00:00:00Z`) + i * 86_400_000).toISOString().slice(0, 10), darkness: null }))
  return { criteria: EFFECTIVE, planned, snapshots, snapshotDigest: "plan-digest", suggestedFileName: "Plan-Backyard-2026-10-29-to-2026-11-04.ics", nights, moonSeparations: [] }
}
function reminderReview(targetId: string) {
  return {
    targetId,
    designation: targetId,
    site: SITE,
    timeZone: "Europe/Amsterdam",
    settingsRevision: 5,
    criteria: { kind: "moon_curves", criteria: EFFECTIVE },
    leadMinutes: 720,
    permission: { state: "granted" },
    appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
    subscriptionRevision: null,
    upcoming: [],
  }
}
const M33 = candidate("t-m33", "M 33")
function blockedSubscription() {
  return {
    targetId: "t-m31",
    siteId: SITE.id,
    siteName: SITE.name,
    siteRevision: SITE.revision,
    settingsRevision: 5,
    criteria: { kind: "moon_curves", criteria: EFFECTIVE },
    leadMinutes: 720,
    state: "blocked",
    blockReason: "permission_denied",
    actions: ["settings", "retry"],
    revision: 4,
    activatedAt: "2026-10-28T10:00:00Z",
    updatedAt: "2026-10-28T10:00:00Z",
  }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/targets", component: TargetsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/targets/$targetId", component: TargetPage }),
  ]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
  return { history }
}

const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})
afterEach(() => {
  cleanup()
  clearMocks()
  setLocale(DEFAULT_LOCALE)
})

describe("Targets list", () => {
  it(
    "lets the Suitable filters column give up width, so Projects, Sessions and Captured stay inside the frame (dyp25)",
    async () => {
      host({ planning_target_rows: () => targetsPage([row(M31)]) })
      renderAt("/targets")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      const strip = [
        { band: "L", grade: "good" },
        { band: "Ha", grade: "marginal" },
        { band: "OIII", grade: "poor" },
      ] as const
      const strong = await within(table).findByRole("img", { name: gradeStripLabel(m, strip) })
      expect(strong.closest(".truncate")).toHaveClass("truncate")
    },
    TEST_MS,
  )

  it(
    "opens each recommendation in place with the Moon, the row separation and the required separation per band",
    async () => {
      const bands = (grade: "marginal" | "poor") => [{ band: "Ha" as const, grade, clearMinutes: 120 }]
      host({
        planning_target_rows: () =>
          targetsPage(
            [
              row(M31, { bands: bands("marginal"), recommendation: "narrowband_only", lunarSeparationDeg: 48 }),
              row(M33, { bands: bands("poor"), recommendation: "avoid_tonight", lunarSeparationDeg: 12 }),
            ],
            { bands: ["Ha"], bandSeparations: [{ band: "Ha", requiredSeparationDeg: 35 }] },
          ),
      })
      renderAt("/targets")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      const user = userEvent.setup()
      for (const [recommendation, separation] of [["narrowband_only", "48°"], ["avoid_tonight", "12°"]] as const) {
        const text = recommendation === "narrowband_only" ? m.targets_recommend_narrowband() : m.targets_recommend_avoid()
        await user.click(await within(table).findByRole("button", { name: m.targets_explain_label({ recommendation: text }) }))
        const panel = await screen.findByRole("dialog", { name: m.targets_explain_label({ recommendation: text }) })
        expect(within(panel).getByText(m.targets_explain_moon({ illumination: "42", age: "6.8" }))).toBeInTheDocument()
        expect(within(panel).getByText(m.targets_explain_row({ separation }))).toBeInTheDocument()
        expect(within(panel).getByText(m.targets_explain_band({ band: "Ha", required: "35°" }))).toBeInTheDocument()
        await user.keyboard("{Escape}")
      }
    },
    TEST_MS,
  )

  it.each(["en-GB", "pt-BR"] as const)(
    "shows the library's graded bands, altitude samples, darkness and Moon, and sends the URL's view, night, site and sort, in %s",
    async (locale) => {
      setLocale(locale)
      const lib = host({ planning_target_rows: () => targetsPage([row(M31)]) })
      renderAt("/targets?night=2026-10-30&site=site-1&sort=-img_time")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      expect(await within(table).findByText("M 31")).toBeInTheDocument()
      expect(within(table).getByText("2h10")).toBeInTheDocument()
      // PLAN-TGT-FR-04: Favourite leads, and Lunar and Opposition show by default.
      const headers = within(table).getAllByRole("columnheader").map((h) => h.textContent ?? "")
      const at = (name: string) => headers.findIndex((h) => h.includes(name))
      expect(at(m.targets_favourite())).toBeLessThan(at(m.targets_designation()))
      expect(at(m.tonight_lunar())).toBeGreaterThan(-1)
      expect(at(m.tonight_opposition())).toBeGreaterThan(-1)
      const strip = [
        { band: "L", grade: "good" },
        { band: "Ha", grade: "marginal" },
        { band: "OIII", grade: "poor" },
      ] as const
      expect(within(table).getByRole("img", { name: gradeStripLabel(m, strip) })).toBeInTheDocument()
      expect(within(table).getByText(m.targets_recommend_broadband()).closest("[data-pill]")).toHaveAttribute("data-pill", "success")
      // The peak is the library's Max alt; its time is the 22:00 UTC sample, where the samples culminate in darkness.
      expect(within(table).getByRole("img", { name: m.tonight_spark_window({ altitude: "71", time: siteTime("2026-10-29T22:00:00.000Z", "Europe/Amsterdam").replace(/ \S+$/, ""), window: siteTimeRange("2026-10-29T20:30:00Z", "2026-10-29T22:40:00Z", "Europe/Amsterdam") }) })).toBeInTheDocument()
      // The darkness line: "Dark" beside the window in the site's zone.
      expect(screen.getByText(siteTimeRange(DARKNESS.startUtc, DARKNESS.endUtc, "Europe/Amsterdam")).closest("[data-dark]")).toHaveTextContent(m.plan_dark())
      // The Moon line, beside the criteria field of the same name.
      expect(screen.getAllByText(m.tonight_moon()).some((el) => el.closest("label") === null)).toBe(true)
      const query = lib.sent("planning_target_rows")[0]?.args.query
      expect(query).toMatchObject({ show: "my_targets", night: "2026-10-30", siteId: "site-1", sort: { column: "img_time", descending: true }, rigs: { kind: "none" } })
      expect(query).toMatchObject({ criteria: null, text: null })
    },
    TEST_MS,
  )

  it(
    "with Suitable filters asks the library for the chosen bands and keeps the order it returns",
    async () => {
      const haOnly = (minutes: number, grade: "good" | "marginal" | "poor") => [{ band: "Ha" as const, grade, clearMinutes: minutes }]
      const lib = host({
        planning_target_rows: () => targetsPage([row(M33, { bands: haOnly(150, "good") }), row(M31, { bands: haOnly(90, "marginal") })]),
      })
      renderAt("/targets?good=Ha")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      await within(table).findByText("M 33")
      const names = within(table)
        .getAllByRole("rowheader")
        .map((cell) => cell.textContent)
      expect(names).toEqual(["M 33", "M 31"])
      expect(lib.sent("planning_target_rows")[0]?.args.query).toMatchObject({ suitableBands: ["Ha"], favourite: null, projectId: null })
    },
    TEST_MS,
  )

  it(
    "without a planning site keeps the rows and says why each planning value is unknown",
    async () => {
      host({
        planning_target_rows: () =>
          targetsPage([row(M31, { maxAltitudeDeg: null, imgTimeMinutes: null, lunarSeparationDeg: null, bands: [], altitudeSamplesDeg: [], recommendation: null, unknownReason: "no_site" })], {
            basis: null,
            moon: null,
            darkness: null,
            planningUnavailable: "no_site",
          }),
      })
      renderAt("/targets")
      expect(await screen.findByText(m.targets_add_site_in_settings())).toBeInTheDocument()
      const table = screen.getByRole("table", { name: m.nav_targets() })
      expect(await within(table).findByText("M 31")).toBeInTheDocument()
      expect(within(table).getAllByText(`– · ${m.targets_reason_no_site()}`).length).toBeGreaterThan(0)
    },
    TEST_MS,
  )

  it(
    "opens a Browse row only when inMyTargets is true, and adds one with a session when false",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([
          row(M31, { favourite: true, inMyTargets: false, sessions: 1 }),
          row(M33, { favourite: false, inMyTargets: true, sessions: 0 }),
        ]),
        targets_search_result_action: (args) => {
          const result = args.result as { target: typeof M31; inMyTargets: boolean }
          return { action: result.inMyTargets ? "open" : "added", target: { candidate: result.target, decisionRevision: 1 } }
        },
      })
      const { history } = renderAt("/targets?mode=browse&cat=messier")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(await within(table).findByText("M 31"))
      await waitFor(() => expect(lib.sent("targets_search_result_action")).toHaveLength(1))
      expect(lib.sent("targets_search_result_action")[0]?.args.result).toMatchObject({ target: { id: "t-m31" }, inMyTargets: false })
      expect(history.location.pathname).toBe("/targets")

      await user.click(within(table).getByText("M 33"))
      await waitFor(() => expect(history.location.pathname).toBe("/targets/t-m33"))
      expect(lib.sent("targets_search_result_action")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "shows a bundled catalogue match for a search My targets lacks, without Search online",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: (args: Record<string, unknown>) => ((args.query as { text?: string | null }).text ? targetsPage([]) : targetsPage([row(M31)])),
        targets_search: () => ({ results: [{ target: M33, source: "catalogue", inMyTargets: false, matchedAlias: null }], simbad: { state: "off" } }),
      })
      renderAt("/targets")
      await user.type(await screen.findByRole("searchbox", { name: m.targets_filter_search_label() }), "M33")
      const table = await screen.findByRole("table", { name: m.targets_caption_search({ query: "M33" }) })
      expect(await within(table).findByText("M 33")).toBeInTheDocument()
      expect(screen.queryByText(m.targets_none_suitable())).toBeNull()
      expect(lib.sent("targets_search")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "lists the bundled catalogue match beside a saved match, labelled with its source, without Search online",
    async () => {
      const user = userEvent.setup()
      host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_search: () => ({
          results: [
            { target: M31, source: "my_targets", inMyTargets: true, matchedAlias: null },
            { target: candidate("t-m31-cat", "M 31 (catalogue)"), source: "catalogue", inMyTargets: false, matchedAlias: null },
          ],
          simbad: { state: "off" },
        }),
      })
      renderAt("/targets")
      await user.type(await screen.findByRole("searchbox", { name: m.targets_filter_search_label() }), "M31")
      const table = await screen.findByRole("table", { name: m.targets_caption_search({ query: "M31" }) })
      const catalogueRow = (await within(table).findByText("M 31 (catalogue)")).closest("tr")!
      expect(within(catalogueRow as HTMLElement).getByText("Bundled catalogue")).toBeInTheDocument()
      const savedRow = within(table).getByText("M 31").closest("tr")!
      expect(within(savedRow as HTMLElement).getByText("My targets")).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "keeps the search open after adding a catalogue result and shows that row as saved",
    async () => {
      const user = userEvent.setup()
      let added = false
      host({
        planning_target_rows: () => targetsPage(added ? [row(M31), row(M33)] : [row(M31)]),
        targets_search: () => ({ results: [{ target: M33, source: "catalogue", inMyTargets: added, matchedAlias: null }], simbad: { state: "off" } }),
        targets_search_result_action: (args) => {
          added = true
          return { action: "added", target: { candidate: (args.result as { target: typeof M33 }).target, decisionRevision: 1 } }
        },
      })
      renderAt("/targets")
      await user.type(await screen.findByRole("searchbox", { name: m.targets_filter_search_label() }), "M33")
      const table = await screen.findByRole("table", { name: m.targets_caption_search({ query: "M33" }) })
      await user.click(await within(table).findByText("M 33"))
      await waitFor(() => expect(within(screen.getByRole("table", { name: m.targets_caption_search({ query: "M33" }) }).querySelector("tbody") as HTMLElement).getByRole("img", { name: m.targets_in_my_targets() })).toBeInTheDocument())
      expect(screen.getByRole("searchbox", { name: m.targets_filter_search_label() })).toHaveValue("M33")
    },
    TEST_MS,
  )

  it(
    "adds a catalogue result as a favourite with the search still open, and opens a result already in My targets",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_search: () => ({
          results: [
            { target: M33, source: "catalogue", inMyTargets: false, matchedAlias: null },
            { target: M31, source: "my_targets", inMyTargets: true, matchedAlias: null },
          ],
          simbad: { state: "searched" },
        }),
        targets_search_result_action: (args) => {
          const result = args.result as { target: typeof M31; inMyTargets: boolean }
          return { action: result.inMyTargets ? "open" : "added", target: { candidate: result.target, decisionRevision: 1 } }
        },
      })
      const { history } = renderAt("/targets?lookup=1")
      await user.type(await screen.findByRole("searchbox", { name: m.targets_filter_search_label() }), "m 3")
      const results = await screen.findByRole("table", { name: m.targets_caption_search({ query: "m 3" }) })
      await user.click(await within(results).findByText("M 33"))
      await waitFor(() => expect(lib.sent("targets_search_result_action")).toHaveLength(1))
      expect(lib.sent("targets_search_result_action")[0]?.args.result).toMatchObject({ source: "catalogue", target: { id: "t-m33" } })
      // The search stays open after an add: same field, same results.
      expect(screen.getByRole("searchbox", { name: m.targets_filter_search_label() })).toHaveValue("m 3")
      expect(screen.getByRole("table", { name: m.targets_caption_search({ query: "m 3" }) })).toBeInTheDocument()
      expect(history.location.pathname).toBe("/targets")
      await user.click(within(results).getByText("M 31"))
      await waitFor(() => expect(history.location.pathname).toBe("/targets/t-m31"))
    },
    TEST_MS,
  )

  /** `targets_search_result_action` as the library answers: open a result in My targets, add any other. */
  const searchAction = (args: Record<string, unknown>) => {
    const result = args.result as { target: typeof M31; inMyTargets: boolean }
    return { action: result.inMyTargets ? "open" : "added", target: { candidate: result.target, decisionRevision: 1 } }
  }

  it(
    "offers Undo after adding a search result, and Undo removes the favourite it added (063 FR-029)",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_search: () => ({ results: [{ target: M33, source: "catalogue", inMyTargets: false, matchedAlias: null }], simbad: { state: "searched" } }),
        targets_search_result_action: searchAction,
        targets_set_favourite: () => true,
      })
      renderAt("/targets?lookup=1")
      await user.type(await screen.findByRole("searchbox", { name: m.targets_filter_search_label() }), "m 3")
      const results = await screen.findByRole("table", { name: m.targets_caption_search({ query: "m 3" }) })
      await user.click(await within(results).findByRole("button", { name: m.actions_for({ name: "M 33" }) }))
      await user.click(await screen.findByRole("menuitem", { name: m.targets_favourite_add() }))
      expect(await screen.findByText(m.store_saved_added_to_my_targets({ name: "M 33" }))).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.wrapup_undo() }))
      await waitFor(() => expect(lib.sent("targets_set_favourite").map((c) => c.args)).toEqual([{ targetId: "t-m33", favourite: false }]))
    },
    TEST_MS,
  )

  it(
    "offers Undo after Add to favourites on an unsaved list row",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M33, { saved: false, favourite: false, inMyTargets: false })]),
        targets_search_result_action: searchAction,
        targets_set_favourite: () => true,
      })
      renderAt("/targets?mode=browse&cat=messier")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(await within(table).findByRole("button", { name: m.actions_for({ name: "M 33" }) }))
      await user.click(await screen.findByRole("menuitem", { name: m.targets_favourite_add() }))
      await user.click(await screen.findByRole("button", { name: m.wrapup_undo() }))
      await waitFor(() => expect(lib.sent("targets_set_favourite").map((c) => c.args)).toEqual([{ targetId: "t-m33", favourite: false }]))
    },
    TEST_MS,
  )

  it(
    "offers no Undo when a stale row's Add changed nothing, so another view's favourite stays",
    async () => {
      const user = userEvent.setup()
      // The row was read before another view favourited M 31: the library answers that the ★ did not change.
      const lib = host({ planning_target_rows: () => targetsPage([row(M31, { favourite: false })]), targets_set_favourite: () => false })
      renderAt("/targets")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(await within(table).findByRole("button", { name: m.actions_for({ name: "M 31" }) }))
      await user.click(await screen.findByRole("menuitem", { name: m.targets_favourite_add() }))
      expect(await screen.findByText(m.store_saved_added_to_my_targets({ name: "M 31" }))).toBeInTheDocument()
      expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull()
      expect(lib.sent("targets_set_favourite")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "says when a failed Sesame search left the online lookup out, without naming SIMBAD, and keeps a failed add visible with Retry",
    async () => {
      const user = userEvent.setup()
      let attempts = 0
      host({
        targets_search: () => ({ results: [{ target: M33, source: "catalogue", inMyTargets: false, matchedAlias: null }], simbad: { state: "not_searched", reason: "the target lookup provider cds sesame is unavailable" } }),
        targets_search_result_action: () => {
          attempts += 1
          if (attempts === 1) refuse("provider_unavailable")
          return { action: "added", target: { candidate: M33, decisionRevision: 1 } }
        },
      })
      renderAt("/targets?q=m%2033&lookup=1")
      expect(await screen.findByText(m.targets_lookup_not_searched())).toBeInTheDocument()
      // The search failed at Sesame: no line credits (or blames) SIMBAD.
      expect(screen.queryByText(/SIMBAD/)).toBeNull()
      const results = await screen.findByRole("table", { name: m.targets_caption_search({ query: "m 33" }) })
      await user.click(await within(results).findByText("M 33"))
      expect(await screen.findByText(m.targets_add_failed({ name: "M 33" }))).toBeInTheDocument()
      expect(screen.getByText(m.action_failure_provider_unavailable())).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(attempts).toBe(2))
      await waitFor(() => expect(screen.queryByText(m.targets_add_failed({ name: "M 33" }))).toBeNull())
    },
    TEST_MS,
  )

  it(
    "says nothing is planned yet, and offers no export or notifications, when no Target is Planned",
    async () => {
      const lib = host({ planning_target_rows: () => targetsPage([row(M31)]), planning_review_plan_calendar_export: () => planReview([], []) })
      renderAt("/targets?view=planned")
      expect(await screen.findByText(m.targets_planned_empty())).toBeInTheDocument()
      expect(lib.sent("planning_review_plan_calendar_export")[0]?.args).toEqual({ query: { siteId: SITE.id, firstNight: NIGHT, nights: 7, criteria: EFFECTIVE.values, moonCurves: { kind: "none" } } })
      for (const name of [`${m.plan_export_calendar()}…`, `${m.targets_enable_notifications()}…`]) {
        const button = screen.getByRole("button", { name })
        expect(button).toHaveAttribute("aria-disabled", "true")
      }
      expect(lib.sent("planning_set_planned")).toEqual([])
      await userEvent.setup().click(screen.getByRole("button", { name: m.project_search_my_targets() }))
      expect(await screen.findByText("M 31")).toBeInTheDocument()
      expect(screen.queryByText(m.targets_planned_empty())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "keeps the seven nights on the calendar when no Planned Target has a window",
    async () => {
      host({
        planning_target_rows: () => targetsPage([row(M31), row(M33)]),
        planning_review_plan_calendar_export: () =>
          planReview(
            [
              { targetId: "t-m31", designation: "M 31" },
              { targetId: "t-m33", designation: "M 33" },
            ],
            [snapshot("t-m31", "M 31", []), snapshot("t-m33", "M 33", [])],
          ),
      })
      renderAt("/targets?view=planned")
      const calendar = await screen.findByRole("table", { name: m.targets_planned_windows() })
      const cells = [...calendar.querySelectorAll<HTMLElement>("[data-week-cell]")]
      expect(cells).toHaveLength(7)
      // An empty night is an empty cell: no line, and no empty-state copy anywhere.
      expect(cells.map((cell) => cell.textContent)).toEqual(["", "", "", "", "", "", ""])
      expect(screen.queryByText(m.plan_nothing_upcoming())).toBeNull()
      for (const name of [`${m.plan_export_calendar()}…`, `${m.targets_enable_notifications()}…`]) expect(screen.getByRole("button", { name })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "lists every planned window of every Planned Target by night and exports them all in one calendar, by keyboard",
    async () => {
      const user = userEvent.setup()
      const m31 = [planWindow("t-m31", "2026-10-29", "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z"), planWindow("t-m31", "2026-10-30", "2026-10-30T19:36:00Z", "2026-10-31T00:26:00Z")]
      const m33 = [planWindow("t-m33", "2026-10-29", "2026-10-29T21:00:00Z", "2026-10-30T02:00:00Z")]
      const review = planReview(
        [
          { targetId: "t-m31", designation: "M 31" },
          { targetId: "t-m33", designation: "M 33" },
        ],
        [snapshot("t-m31", "M 31", m31), snapshot("t-m33", "M 33", m33)],
      )
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31), row(M33)]),
        planning_review_plan_calendar_export: () => review,
        planning_export_plan_calendar: () => ({ saved: true, path: { encoding: "unix-bytes", payload: [], display: "/Users/me/Plan.ics" }, byteCount: 900, sha256: "ab", windowCount: 3 }),
      })
      renderAt("/targets?view=planned")
      await screen.findByText("M 33")
      const calendar = document.querySelector<HTMLElement>("[data-night-week]")!
      expect(calendar).toHaveAccessibleName(m.targets_planned_windows())
      // One column per night of the plan, each night's windows in time order, every Target's windows listed.
      const nights = [...calendar.querySelectorAll<HTMLElement>("[data-week-night]")]
      expect(nights).toHaveLength(7)
      const names = (night: HTMLElement) => [...night.querySelectorAll("[data-week-name]")].map((n) => n.textContent)
      expect(nights.map(names)).toEqual([["M 31", "M 33"], ["M 31"], [], [], [], [], []])
      expect(within(nights[0]!).getByText(siteTimeRange(m33[0]!.startUtc, m33[0]!.endUtc, "Europe/Amsterdam"))).toBeInTheDocument()
      expect(calendar.querySelector("table")).toBeNull()
      const exportButton = screen.getByRole("button", { name: `${m.plan_export_calendar()}…` })
      exportButton.focus()
      await user.keyboard("{Enter}")
      const dialog = await screen.findByRole("dialog", { name: m.targets_export_plan_title() })
      expect(within(dialog).getByText(review.suggestedFileName)).toBeInTheDocument()
      expect(within(dialog).getByText(m.targets_plan_windows_count({ count: 3, targets: 2 }))).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.plan_export_calendar() }))
      await waitFor(() => expect(lib.sent("planning_export_plan_calendar")).toHaveLength(1))
      expect(lib.sent("planning_export_plan_calendar")[0]?.args).toEqual({
        query: { siteId: SITE.id, firstNight: NIGHT, nights: 7, criteria: EFFECTIVE.values, moonCurves: { kind: "none" } },
        snapshotDigest: "plan-digest",
      })
    },
    TEST_MS,
  )

  it(
    "enables notifications for every Planned Target with the confirmed lead time",
    async () => {
      const user = userEvent.setup()
      const review = planReview(
        [
          { targetId: "t-m31", designation: "M 31" },
          { targetId: "t-m33", designation: "M 33" },
        ],
        [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])],
      )
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31), row(M33)]),
        planning_review_plan_calendar_export: () => review,
        planning_review_reminders: (args) => reminderReview((args.reminder as { targetId: string }).targetId),
        planning_enable_reminders: (args) => ({ targetId: (args.reminder as { targetId: string }).targetId, state: "enabled" }),
      })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
      expect(await within(dialog).findByText("M 33")).toBeInTheDocument()
      const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
      await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(confirm)
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(2))
      expect(lib.sent("planning_enable_reminders").map((c) => (c.args.reminder as { targetId: string; leadMinutes: number })).map((r) => [r.targetId, r.leadMinutes])).toEqual([
        ["t-m31", 720],
        ["t-m33", 720],
      ])
      expect(lib.sent("planning_enable_reminders")[0]?.args).toMatchObject({ siteId: SITE.id, siteRevision: SITE.revision, settingsRevision: 5, expectedRevision: null })
    },
    TEST_MS,
  )

  it(
    "reviews a legacy Retry for the blocked Targets only, with the replacement Moon curves",
    async () => {
      const user = userEvent.setup()
      const review = planReview(
        [
          { targetId: "t-m31", designation: "M 31" },
          { targetId: "t-m33", designation: "M 33" },
        ],
        [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])],
      )
      // Only M 31 has a subscription: a legacy fixed-Moon one the OS blocked.
      const legacy = { ...blockedSubscription(), criteria: { kind: "fixed_moon", criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "none" }, minDurationMinutes: 60 } } }
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31), row(M33)]),
        planning_review_plan_calendar_export: () => review,
        planning_review_reminders: (args) => reminderReview((args.reminder as { targetId: string }).targetId),
        planning_reminder_status: () => ({ schedulerRunning: true, permission: { state: "denied" }, appClosedDelivery: { available: false, reason: "no_installed_scheduler" }, subscriptions: [legacy], upcoming: [], deliveries: [] }),
        planning_enable_reminders: (args) => ({ ...legacy, targetId: (args.reminder as { targetId: string }).targetId, state: "enabled", blockReason: null, actions: [] }),
      })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.verb_retry()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
      expect(await within(dialog).findByText("M 31")).toBeInTheDocument()
      expect(within(dialog).queryByText("M 33")).toBeNull()
      // The replacement rule is shown band by band before it is confirmed.
      expect(await within(dialog).findByText(m.tonight_moon_limits())).toBeInTheDocument()
      expect(within(dialog).getByText(`OIII · ${m.tonight_avoidance({ separation: "110", width: "10" })}`)).toBeInTheDocument()
      expect(within(dialog).getByText(`Ha · ${m.tonight_avoidance({ separation: "60", width: "7" })}`)).toBeInTheDocument()
      const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
      await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(confirm)
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(1))
      expect((lib.sent("planning_enable_reminders")[0]?.args.reminder as { targetId: string }).targetId).toBe("t-m31")
    },
    TEST_MS,
  )

  describe("Retry of blocked notifications in the Planned header", () => {
    const legacy = (targetId: string) => ({
      ...blockedSubscription(),
      targetId,
      criteria: { kind: "fixed_moon", criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "none" }, minDurationMinutes: 60 } },
    })
    const modern = (targetId: string, projectId: string, leadMinutes: number, revision: number) => ({
      ...blockedSubscription(),
      targetId,
      leadMinutes,
      revision,
      criteria: { kind: "moon_curves", criteria: { ...EFFECTIVE, projectId, overrideRevision: revision + 10 } },
    })
    const retryHost = (subscriptions: unknown[]) => {
      const review = planReview(
        [
          { targetId: "t-m31", designation: "M 31" },
          { targetId: "t-m33", designation: "M 33" },
        ],
        [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])],
      )
      return host({
        planning_target_rows: () => targetsPage([row(M31), row(M33)]),
        planning_review_plan_calendar_export: () => review,
        planning_review_reminders: (args) => reminderReview((args.reminder as { targetId: string }).targetId),
        planning_reminder_status: () => ({ schedulerRunning: true, permission: { state: "denied" }, appClosedDelivery: { available: false, reason: "no_installed_scheduler" }, subscriptions, upcoming: [], deliveries: [] }),
        planning_enable_reminders: (args) => ({ ...blockedSubscription(), targetId: (args.reminder as { targetId: string }).targetId, state: "enabled", blockReason: null, actions: [] }),
      })
    }
    const reminders = (lib: ReturnType<typeof retryHost>) =>
      lib.sent("planning_enable_reminders").map((c) => ({ ...(c.args.reminder as { targetId: string; projectId: string | null; leadMinutes: number }), expectedRevision: c.args.expectedRevision, overrideRevision: c.args.overrideRevision }))

    it(
      "replays a modern Target with its own Project and lead and reviews the legacy Target only",
      async () => {
        const user = userEvent.setup()
        const lib = retryHost([legacy("t-m31"), modern("t-m33", "p-33", 30, 7)])
        renderAt("/targets?view=planned")
        await user.click(await screen.findByRole("button", { name: `${m.verb_retry()}…` }))
        const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
        expect(await within(dialog).findByText("M 31")).toBeInTheDocument()
        expect(within(dialog).queryByText("M 33")).toBeNull()
        // The modern Target is replayed as it was confirmed, before the review is confirmed.
        await waitFor(() => expect(reminders(lib)).toHaveLength(1))
        expect(reminders(lib)[0]).toMatchObject({ targetId: "t-m33", projectId: "p-33", leadMinutes: 30, expectedRevision: 7, overrideRevision: 17 })
        const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
        await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
        await user.click(confirm)
        await waitFor(() => expect(reminders(lib)).toHaveLength(2))
        expect(reminders(lib)[1]).toMatchObject({ targetId: "t-m31", projectId: null, leadMinutes: 720 })
      },
      TEST_MS,
    )

    it(
      "reviews legacy Targets only and sends nothing before the review is confirmed",
      async () => {
        const user = userEvent.setup()
        const lib = retryHost([legacy("t-m31"), legacy("t-m33")])
        renderAt("/targets?view=planned")
        await user.click(await screen.findByRole("button", { name: `${m.verb_retry()}…` }))
        const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
        expect(await within(dialog).findByText("M 33")).toBeInTheDocument()
        expect(within(dialog).getByText("M 31")).toBeInTheDocument()
        expect(reminders(lib)).toHaveLength(0)
        const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
        await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
        await user.click(confirm)
        await waitFor(() => expect(reminders(lib)).toHaveLength(2))
        expect(reminders(lib).map((r) => [r.targetId, r.projectId, r.leadMinutes])).toEqual([
          ["t-m31", null, 720],
          ["t-m33", null, 720],
        ])
      },
      TEST_MS,
    )

    it(
      "replays modern Targets without opening the review",
      async () => {
        const user = userEvent.setup()
        const lib = retryHost([modern("t-m33", "p-33", 30, 7)])
        renderAt("/targets?view=planned")
        await user.click(await screen.findByRole("button", { name: m.verb_retry() }))
        await waitFor(() => expect(reminders(lib)).toHaveLength(1))
        expect(reminders(lib)[0]).toMatchObject({ targetId: "t-m33", projectId: "p-33", leadMinutes: 30, expectedRevision: 7 })
        expect(screen.queryByRole("dialog", { name: m.targets_plan_notifications_title() })).toBeNull()
      },
      TEST_MS,
    )

    it(
      "replays two modern Targets with different Projects, each with its own lead and revisions",
      async () => {
        const user = userEvent.setup()
        const lib = retryHost([modern("t-m31", "p-31", 30, 4), modern("t-m33", "p-33", 90, 9)])
        renderAt("/targets?view=planned")
        await user.click(await screen.findByRole("button", { name: m.verb_retry() }))
        await waitFor(() => expect(reminders(lib)).toHaveLength(2))
        expect(reminders(lib)[0]).toMatchObject({ targetId: "t-m31", projectId: "p-31", leadMinutes: 30, expectedRevision: 4, overrideRevision: 14 })
        expect(reminders(lib)[1]).toMatchObject({ targetId: "t-m33", projectId: "p-33", leadMinutes: 90, expectedRevision: 9, overrideRevision: 19 })
      },
      TEST_MS,
    )
  })

  it(
    "shows a denied notification permission in the Planned header with Settings and Retry",
    async () => {
      const user = userEvent.setup()
      const review = planReview([{ targetId: "t-m31", designation: "M 31" }], [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])])
      let subs: ReturnType<typeof blockedSubscription>[] = []
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_review_plan_calendar_export: () => review,
        planning_review_reminders: (args) => ({ ...reminderReview((args.reminder as { targetId: string }).targetId), permission: { state: "not_determined" } }),
        planning_reminder_status: () => ({ schedulerRunning: true, permission: { state: "denied" }, appClosedDelivery: { available: false, reason: "no_installed_scheduler" }, subscriptions: subs, upcoming: [], deliveries: [] }),
        planning_enable_reminders: () => {
          subs = [blockedSubscription()]
          return subs[0]
        },
        planning_open_notification_settings: () => ({ opened: true, reason: null }),
      })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
      const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
      await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(confirm)
      expect(await screen.findByText(m.targets_notifications_blocked({ reason: m.plan_reason_notifications_denied() }))).toBeInTheDocument()
      expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.targets_notification_settings() }))
      await waitFor(() => expect(lib.sent("planning_open_notification_settings")).toHaveLength(1))
    },
    TEST_MS,
  )

  it(
    "shows notifications on for the site in the Planned header after Retry succeeds",
    async () => {
      const user = userEvent.setup()
      const review = planReview([{ targetId: "t-m31", designation: "M 31" }], [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])])
      let subs: Array<ReturnType<typeof blockedSubscription>> = []
      let calls = 0
      host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_review_plan_calendar_export: () => review,
        planning_review_reminders: (args) => ({ ...reminderReview((args.reminder as { targetId: string }).targetId), permission: { state: "not_determined" } }),
        planning_reminder_status: () => ({ schedulerRunning: true, permission: { state: "denied" }, appClosedDelivery: { available: false, reason: "no_installed_scheduler" }, subscriptions: subs, upcoming: [], deliveries: [] }),
        planning_enable_reminders: () => {
          calls += 1
          subs = [calls === 1 ? blockedSubscription() : { ...blockedSubscription(), state: "enabled", blockReason: null as never, actions: [] as never }]
          return subs[0]
        },
      })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
      const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
      await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(confirm)
      await user.click(await screen.findByRole("button", { name: m.verb_retry() }))
      expect(await screen.findByText(m.targets_notifications_on({ summary: `${SITE.name} · ${m.plan_lead_hours({ count: 12 })}` }))).toBeInTheDocument()
      expect(screen.queryByText(/Notifications blocked/)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "shows no blocked notice in the Planned header when notifications are enabled",
    async () => {
      const user = userEvent.setup()
      const review = planReview([{ targetId: "t-m31", designation: "M 31" }], [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])])
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_review_plan_calendar_export: () => review,
        planning_review_reminders: (args) => reminderReview((args.reminder as { targetId: string }).targetId),
        planning_enable_reminders: (args) => ({ ...blockedSubscription(), targetId: (args.reminder as { targetId: string }).targetId, state: "enabled", blockReason: null, actions: [] }),
      })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_plan_notifications_title() })
      const confirm = within(dialog).getByRole("button", { name: m.targets_enable_notifications() })
      await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(confirm)
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(1))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      expect(screen.queryByText(/Notifications blocked/)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "lists each exported window by Target, night and local time in the export dialog",
    async () => {
      const user = userEvent.setup()
      const m31 = [planWindow("t-m31", "2026-10-29", "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z"), planWindow("t-m31", "2026-10-30", "2026-10-30T19:36:00Z", "2026-10-31T00:26:00Z")]
      const review = planReview([{ targetId: "t-m31", designation: "M 31" }], [snapshot("t-m31", "M 31", m31)])
      host({ planning_target_rows: () => targetsPage([row(M31)]), planning_review_plan_calendar_export: () => review })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.plan_export_calendar()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_export_plan_title() })
      for (const w of m31) {
        expect(within(dialog).getByText(siteTimeRange(w.startUtc, w.endUtc, "Europe/Amsterdam"), { exact: false })).toBeInTheDocument()
        expect(within(dialog).getByText(`M 31 · ${formatNight(w.night, true)} · `, { exact: false })).toBeInTheDocument()
      }
    },
    TEST_MS,
  )

  it(
    "shows the library's own error when the plan cannot be read, and offers no export or notifications",
    async () => {
      host({ planning_target_rows: () => targetsPage([row(M31)]), planning_review_plan_calendar_export: () => refuse("provider_unavailable") })
      renderAt("/targets?view=planned")
      expect(await screen.findByText(m.action_failure_provider_unavailable())).toBeInTheDocument()
      for (const name of [`${m.plan_export_calendar()}…`, `${m.targets_enable_notifications()}…`]) expect(screen.getByRole("button", { name })).toHaveAttribute("aria-disabled", "true")
    },
    TEST_MS,
  )

  it(
    "keeps the export dialog open with the library's error when the export is refused",
    async () => {
      const user = userEvent.setup()
      const review = planReview([{ targetId: "t-m31", designation: "M 31" }], [snapshot("t-m31", "M 31", [planWindow("t-m31", NIGHT, "2026-10-29T19:40:00Z", "2026-10-30T00:30:00Z")])])
      host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_review_plan_calendar_export: () => review,
        planning_export_plan_calendar: () => refuse("conflict", "review"),
      })
      renderAt("/targets?view=planned")
      await user.click(await screen.findByRole("button", { name: `${m.plan_export_calendar()}…` }))
      const dialog = await screen.findByRole("dialog", { name: m.targets_export_plan_title() })
      await user.click(within(dialog).getByRole("button", { name: m.plan_export_calendar() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows a result row with no Add button, and a star on a favourite result",
    async () => {
      host({
        targets_search: () => ({
          results: [
            { target: M33, source: "catalogue", favourite: false, inMyTargets: false, matchedAlias: null },
            { target: M31, source: "my_targets", favourite: true, inMyTargets: true, matchedAlias: null },
          ],
          simbad: { state: "searched" },
        }),
      })
      renderAt("/targets?q=m%2033&lookup=1")
      const results = await screen.findByRole("table", { name: m.targets_caption_search({ query: "m 33" }) })
      expect(await within(results).findByText("M 33")).toBeInTheDocument()
      expect(within(results).queryByRole("button", { name: m.verb_add() })).toBeNull()
      expect(within(results).queryByRole("button", { name: m.targets_favourite_add() })).toBeNull()
      expect(within(results).getAllByRole("img", { name: m.targets_favourite() })).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "Clear empties every filter in one URL change",
    async () => {
      const user = userEvent.setup()
      host({ planning_target_rows: () => targetsPage([row(M31)]) })
      const { history } = renderAt("/targets?fav=yes&good=Ha")
      await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(await screen.findByRole("button", { name: m.filters_clear() }))
      await waitFor(() => expect(history.location.search).not.toContain("fav"))
      expect(history.location.search).not.toContain("good")
    },
    TEST_MS,
  )

  it(
    "filters a list longer than one page in the library, so Favourite stays available",
    async () => {
      const lib = host({ planning_target_rows: () => targetsPage([row(M33, { favourite: false })], { total: 1500 }) })
      renderAt("/targets?fav=no")
      const table = await screen.findByRole("table", { name: m.nav_targets() })
      expect(await within(table).findByText("M 33")).toBeInTheDocument()
      expect(lib.sent("planning_target_rows")[0]?.args.query).toMatchObject({ favourite: false })
      const facet = screen.getByRole("button", { name: m.filter_bar_facet_value({ label: m.targets_favourite(), value: m.targets_favourite_no() }) })
      expect(facet).not.toHaveAttribute("aria-disabled", "true")
    },
    TEST_MS,
  )

  it(
    "plans for this Project's rigs, then one chosen rig, and Clear Project keeps the chosen rig",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31, { projects: [{ projectId: "p1", name: "Andromeda" }] })]),
        library_list_equipment: () => [{ id: "rig-1", name: "Astro-T7", camera: null, telescope: null, focalLengthMm: null, pixelSizeUm: null, sensorWidthPx: null, sensorHeightPx: null, colorKind: "mono", decisionRevision: 1, state: "confirmed", provenance: { source: "user" } }],
      })
      const { history } = renderAt("/targets?project=p1&rig=project")
      await screen.findByRole("table", { name: m.nav_targets() })
      expect(lib.sent("planning_target_rows")[0]?.args.query).toMatchObject({ rigs: { kind: "project", projectId: "p1" } })
      expect(lib.sent("targets_presets_list")[0]?.args.rigs).toEqual({ kind: "project", projectId: "p1" })
      await user.click(screen.getByRole("button", { name: m.filter_bar_facet_value({ label: m.targets_rig(), value: m.targets_project_rigs_plain() }) }))
      await user.click(await screen.findByRole("menuitemradio", { name: "Astro-T7" }))
      await waitFor(() => expect(lib.sent("planning_target_rows").some((c) => (c.args.query as { rigs: unknown }).rigs && JSON.stringify((c.args.query as { rigs: unknown }).rigs) === JSON.stringify({ kind: "rig", equipmentId: "rig-1" }))).toBe(true))
      await user.click(screen.getByRole("button", { name: m.targets_clear_project() }))
      await waitFor(() => expect(history.location.search).not.toContain("project"))
      expect(history.location.search).toContain("rig=rig-1")
    },
    TEST_MS,
  )

  it(
    "shows a built-in preset as filter values, not a sentence",
    async () => {
      host({ planning_target_rows: () => targetsPage([row(M31)]) })
      renderAt("/targets?preset=best_tonight_broadband")
      await screen.findByRole("table", { name: m.nav_targets() })
      expect(await screen.findByText(new RegExp("Img time > 0 · Broadband available"))).toBeInTheDocument()
      expect(screen.queryByText(/is above 0 and a broadband filter is ok tonight/)).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "saves the current filters as a preset and checks it",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_preset_save: (args) => ({ id: "p9", name: args.name, filters: args.filters, revision: 1 }),
      })
      const { history } = renderAt("/targets?mode=browse&cat=messier")
      await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(screen.getByRole("button", { name: m.filter_bar_presets() }))
      await user.click(await screen.findByRole("menuitem", { name: m.filter_bar_preset_save_ellipsis() }))
      await user.type(await screen.findByRole("textbox", { name: m.filter_bar_preset_name() }), "Messier tonight")
      await user.click(screen.getByRole("button", { name: m.filter_bar_preset_create() }))
      await waitFor(() => expect(lib.sent("targets_preset_save")).toHaveLength(1))
      expect(lib.sent("targets_preset_save")[0]?.args).toEqual({ name: "Messier tonight", filters: { show: "browse", catalogues: ["messier"], preset: null, favourite: null, suitableBands: [], rigId: null } })
      await waitFor(() => expect(history.location.search).toContain("saved=p9"))
    },
    TEST_MS,
  )

  it(
    "saves the current sort with a preset, and a saved sort comes back in the URL",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_preset_save: (args) => ({ id: "p9", name: args.name, filters: args.filters, revision: 1 }),
      })
      renderAt("/targets?mode=browse&sort=-img_time")
      await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(screen.getByRole("button", { name: m.filter_bar_presets() }))
      await user.click(await screen.findByRole("menuitem", { name: m.filter_bar_preset_save_ellipsis() }))
      await user.type(await screen.findByRole("textbox", { name: m.filter_bar_preset_name() }), "Longest first")
      await user.click(screen.getByRole("button", { name: m.filter_bar_preset_create() }))
      await waitFor(() => expect(lib.sent("targets_preset_save")).toHaveLength(1))
      expect(lib.sent("targets_preset_save")[0]?.args.filters).toMatchObject({ sort: { column: "img_time", descending: true } })
    },
    TEST_MS,
  )

  it(
    "applies a saved preset's sort: from another sort, choosing it puts its sort back in the URL",
    async () => {
      const user = userEvent.setup()
      host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_presets_list: () => ({ builtin: [], saved: [{ id: "p1", name: "Longest first", filters: { show: "browse", catalogues: [], suitableBands: [], sort: { column: "img_time", descending: true } }, revision: 1 }] }),
      })
      const { history } = renderAt("/targets?mode=browse&sort=max_alt")
      await screen.findByRole("table", { name: m.nav_targets() })
      expect(history.location.search).toContain("sort=max_alt")
      await user.click(screen.getByRole("button", { name: m.filter_bar_presets() }))
      await user.click(await screen.findByRole("menuitemradio", { name: "Longest first" }))
      await waitFor(() => expect(history.location.search).toContain("saved=p1"))
      expect(history.location.search).toContain("sort=-img_time")
      expect(history.location.search).not.toContain("max_alt")
    },
    TEST_MS,
  )

  it(
    "renames a saved preset at its revision, and a stale revision reads the presets again",
    async () => {
      const user = userEvent.setup()
      let renames = 0
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_presets_list: () => ({ builtin: [], saved: [{ id: "p1", name: "Galaxies", filters: {}, revision: 2 }] }),
        targets_preset_rename: (args) => {
          renames += 1
          if (renames === 1) refuse("conflict", "review")
          return { id: "p1", name: args.name, filters: {}, revision: 3 }
        },
      })
      renderAt("/targets?saved=p1")
      await user.click(await screen.findByRole("button", { name: `${m.targets_rename_preset()}…` }))
      const dialog = await screen.findByRole("dialog")
      const name = within(dialog).getByRole("textbox", { name: m.filter_bar_preset_name() })
      await user.clear(name)
      await user.type(name, "Spring galaxies")
      await user.click(within(dialog).getByRole("button", { name: m.equipment_rename() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(lib.sent("targets_preset_rename")[0]?.args).toEqual({ preset: { kind: "saved", id: "p1" }, name: "Spring galaxies", expectedRevision: 2 })
      await waitFor(() => expect(lib.sent("targets_presets_list").length).toBeGreaterThan(1))
      // After a failure the dialog's action reads Retry.
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(renames).toBe(2))
    },
    TEST_MS,
  )

  it(
    "deletes a saved preset at its revision; a refused delete stays visible with Dismiss",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        targets_presets_list: () => ({ builtin: [], saved: [{ id: "p1", name: "Galaxies", filters: {}, revision: 2 }] }),
        targets_preset_delete: () => refuse("conflict", "review"),
      })
      renderAt("/targets")
      await screen.findByRole("table", { name: m.nav_targets() })
      await user.click(screen.getByRole("button", { name: m.filter_bar_presets() }))
      await user.click(await screen.findByRole("menuitem", { name: m.filter_bar_preset_delete() }))
      // The submenu item is pressed while the submenu still animates open, so it is clicked directly.
      fireEvent.click(await screen.findByRole("menuitem", { name: "Galaxies" }))
      const confirm = await screen.findByRole("alertdialog", { name: m.filter_bar_preset_delete_title({ name: "Galaxies" }) })
      await user.click(within(confirm).getByRole("button", { name: m.filter_bar_preset_delete() }))
      expect(await screen.findByText(m.targets_preset_failed())).toBeInTheDocument()
      expect(lib.sent("targets_preset_delete")[0]?.args).toEqual({ preset: { kind: "saved", id: "p1" }, expectedRevision: 2 })
      expect(screen.getByText(m.action_failure_conflict())).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.verb_dismiss() }))
      await waitFor(() => expect(screen.queryByText(m.targets_preset_failed())).toBeNull())
    },
    TEST_MS,
  )

  it(
    "saves Moon limits as the library criteria at their revision, and a stale revision keeps the dialog and reads them again",
    async () => {
      const user = userEvent.setup()
      const curve = { distanceDeg: 120, widthDays: 7 }
      let record = { criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { L: curve, R: curve, G: curve, B: curve, Ha: curve, SII: curve, OIII: curve }, minDurationMinutes: 60 }, revision: 7 }
      // Another writer saved OIII before the first save, which is refused as stale.
      const theirs = { distanceDeg: 45, widthDays: 3 }
      let saves = 0
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_library_criteria: () => record,
        planning_save_library_criteria: (args) => {
          saves += 1
          if (saves === 1) {
            record = { criteria: { ...record.criteria, moon: { ...record.criteria.moon, OIII: theirs } }, revision: 8 }
            refuse("conflict", "review")
          }
          return { criteria: args.criteria, revision: 9 }
        },
      })
      renderAt("/targets")
      await user.click(await screen.findByRole("button", { name: `${m.tonight_moon_limits()}…` }))
      const dialog = await screen.findByRole("dialog")
      const separation = within(dialog).getByRole("spinbutton", { name: m.moon_limits_cell({ band: "L", field: m.tonight_curve_separation() }) })
      await user.clear(separation)
      await user.type(separation, "90")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      const sent = lib.sent("planning_save_library_criteria")[0]?.args as { criteria: { moon: { L: unknown }; minAltitudeDeg: number }; expectedRevision: number }
      expect(sent.expectedRevision).toBe(7)
      expect(sent.criteria.moon.L).toEqual({ distanceDeg: 90, widthDays: 7 })
      expect(sent.criteria.minAltitudeDeg).toBe(30)
      expect(lib.sent("workflow_settings_save")).toEqual([])
      await waitFor(() => expect(lib.sent("planning_library_criteria").length).toBeGreaterThan(1))
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(saves).toBe(2))
      const retried = lib.sent("planning_save_library_criteria")[1]?.args as { criteria: { moon: Record<string, unknown> }; expectedRevision: number }
      expect(retried.expectedRevision).toBe(8)
      expect(retried.criteria.moon.L).toEqual({ distanceDeg: 90, widthDays: 7 })
      expect(retried.criteria.moon.OIII).toEqual(theirs)
    },
    TEST_MS,
  )

  it(
    "asks the user to resolve an edited Moon band another writer changed too, and saves the user's value on the next Save",
    async () => {
      const user = userEvent.setup()
      const curve = { distanceDeg: 120, widthDays: 7 }
      let record = { criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { L: curve, R: curve, G: curve, B: curve, Ha: curve, SII: curve, OIII: curve }, minDurationMinutes: 60 }, revision: 7 }
      const theirs = { distanceDeg: 45, widthDays: 3 }
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_library_criteria: () => record,
        planning_save_library_criteria: (args) => {
          if (args.expectedRevision !== record.revision) refuse("conflict", "review")
          record = { criteria: args.criteria as typeof record.criteria, revision: record.revision + 1 }
          return record
        },
      })
      renderAt("/targets")
      await user.click(await screen.findByRole("button", { name: `${m.tonight_moon_limits()}…` }))
      const dialog = await screen.findByRole("dialog")
      const separation = within(dialog).getByRole("spinbutton", { name: m.moon_limits_cell({ band: "L", field: m.tonight_curve_separation() }) })
      await user.clear(separation)
      await user.type(separation, "90")
      // Another writer saves L before this Save.
      record = { criteria: { ...record.criteria, moon: { ...record.criteria.moon, L: theirs } }, revision: 8 }
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(lib.sent("planning_library_criteria").length).toBeGreaterThan(1))
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(lib.sent("planning_save_library_criteria")).toHaveLength(1)
      expect(separation).toHaveAttribute("aria-invalid", "true")
      expect(separation).toHaveValue(90)
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(lib.sent("planning_save_library_criteria")).toHaveLength(2))
      const saved = lib.sent("planning_save_library_criteria")[1]?.args as { criteria: { moon: Record<string, unknown> }; expectedRevision: number }
      expect(saved.expectedRevision).toBe(8)
      expect(saved.criteria.moon.L).toEqual({ distanceDeg: 90, widthDays: 7 })
    },
    TEST_MS,
  )

  it(
    "edits each band's Moon limits in place: no filter to select, the edited row saves, an invalid cell is marked and nothing is sent",
    async () => {
      const user = userEvent.setup()
      const curve = { distanceDeg: 120, widthDays: 7 }
      const record = { criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { L: curve, R: curve, G: curve, B: curve, Ha: curve, SII: curve, OIII: curve }, minDurationMinutes: 60 }, revision: 7 }
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_library_criteria: () => record,
        planning_save_library_criteria: (args) => ({ criteria: args.criteria, revision: 8 }),
      })
      renderAt("/targets")
      await user.click(await screen.findByRole("button", { name: `${m.tonight_moon_limits()}…` }))
      const dialog = await screen.findByRole("dialog")
      const cell = (band: string, field: string) => within(dialog).getByRole("spinbutton", { name: m.moon_limits_cell({ band, field }) })
      expect(within(dialog).queryByRole("combobox")).toBeNull()
      // Invalid: marked, focused, nothing sent.
      const oiii = cell("OIII", m.tonight_curve_separation())
      await user.clear(oiii)
      await user.type(oiii, "999")
      const before = dialog.textContent
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(oiii).toHaveAttribute("aria-invalid", "true")
      // No added text, no Retry: an invalid cell is marked and nothing else changes.
      expect(dialog.textContent).toBe(before)
      expect(within(dialog).queryByRole("button", { name: m.verb_retry() })).toBeNull()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).not.toHaveAttribute("aria-disabled", "true")
      expect(cell("L", m.tonight_curve_separation())).not.toHaveAttribute("aria-invalid")
      await waitFor(() => expect(oiii).toHaveFocus())
      expect(lib.sent("planning_save_library_criteria")).toEqual([])
      // Valid: the edited band saves, the others are unchanged.
      await user.clear(oiii)
      await user.type(oiii, "60")
      expect(oiii).not.toHaveAttribute("aria-invalid")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(lib.sent("planning_save_library_criteria")).toHaveLength(1))
      const sent = lib.sent("planning_save_library_criteria")[0]?.args as { criteria: { moon: Record<string, unknown> } }
      expect(sent.criteria.moon.OIII).toEqual({ distanceDeg: 60, widthDays: 7 })
      expect(sent.criteria.moon.L).toEqual(curve)
    },
    TEST_MS,
  )
})

describe("Targets planning site", () => {
  it(
    "makes the picked site the shared planning site, never the default (J20 S7)",
    async () => {
      const user = userEvent.setup()
      const saved = { ...SITE, timeZone: "Europe/Amsterdam", createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_list_sites: () => ({ sites: [saved, { ...saved, id: "site-2", name: "Remote site" }], defaultSiteId: null, settingsRevision: 5 }),
      })
      const shared = renderHook(() => usePlanningSite())
      renderAt("/targets")
      await user.click(await screen.findByRole("combobox", { name: m.plan_site() }))
      await user.click(await screen.findByRole("option", { name: "Remote site" }))
      await waitFor(() => expect(shared.result.current).toBe("site-2"))
      expect(lib.sent("planning_set_default_site")).toEqual([])
      act(() => pickPlanningSite(null))
    },
    TEST_MS,
  )

  it(
    "opens at the shared site when the URL names none, and the URL wins when it does",
    async () => {
      const saved = { ...SITE, timeZone: "Europe/Amsterdam", createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_list_sites: () => ({ sites: [saved, { ...saved, id: "site-2", name: "Remote site" }], defaultSiteId: null, settingsRevision: 5 }),
      })
      act(() => pickPlanningSite("site-2"))
      renderAt("/targets")
      await waitFor(() => expect(lib.sent("planning_target_rows").at(-1)?.args.query).toMatchObject({ siteId: "site-2" }))
      expect(lib.sent("planning_target_rows").some((c) => (c.args.query as { siteId: string | null }).siteId === null)).toBe(false)
      cleanup()
      renderAt("/targets?site=site-1")
      await waitFor(() => expect(lib.sent("planning_target_rows").at(-1)?.args.query).toMatchObject({ siteId: "site-1" }))
      act(() => pickPlanningSite(null))
    },
    TEST_MS,
  )

  it(
    "reads the opened Target at the shared site when the URL names none",
    async () => {
      const user = userEvent.setup()
      const saved = { ...SITE, timeZone: "Europe/Amsterdam", createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
      const lib = host({
        planning_target_rows: () => targetsPage([row(M31)]),
        planning_list_sites: () => ({ sites: [saved, { ...saved, id: "remote", name: "Remote site" }], defaultSiteId: null, settingsRevision: 5 }),
        targets_get: () => targetDetail(row(M31)),
      })
      act(() => pickPlanningSite("remote"))
      renderAt("/targets")
      await user.click(await screen.findByText("M 31"))
      await waitFor(() => expect(lib.sent("targets_get").length).toBeGreaterThan(0))
      expect(lib.sent("targets_get")[0]?.args).toMatchObject({ context: { siteId: "remote" } })
      act(() => pickPlanningSite(null))
    },
    TEST_MS,
  )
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
      await user.click(await screen.findByRole("option", { name: m.criteria_darkness_civil() }))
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
    "says no Project subject has a planned window, rather than nothing planned, when only other Targets have one",
    async () => {
      const review = planReview([{ targetId: M31.id, designation: "M 31" }], [snapshot(M31.id, "M 31", [planWindow(M31.id, NIGHT, "2026-10-29T20:00:00Z", "2026-10-30T01:00:00Z")])])
      host({
        planning_target_rows: () => targetsPage([row(NGC7000)]),
        planning_review_plan_calendar_export: () => review,
        planning_project_windows: () => ({ projectId: "prj_cygnus", projectName: "NGC 7000 HOO", revision: 1, site: SITE, timeZone: "Europe/Amsterdam", unavailableReason: null, subjects: [], planner: null }),
      })
      renderAt("/targets?view=planned&project=prj_cygnus")
      expect(await screen.findByText("No NGC 7000 HOO subject has a planned window this week")).toBeInTheDocument()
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
