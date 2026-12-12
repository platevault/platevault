/**
 * The Project page's Planning box (065 PRJ-FR-07, J20 S7) over a mocked
 * library host: tonight's Moon and darkness at the planning site, each
 * subject's best window tonight, its next window and its goal gaps, and the
 * box's loading, unavailable and failed reads.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, renderHook, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { NoWindowReason, PlanCriteria, PlanningSites, ProjectInputs_Serialize, ProjectPlanning_Serialize, ProjectSummary, TargetsPage_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { pickPlanningSite, usePlanningSite } from "@/components/domain/planning-site"
import { siteTime, siteTimeRange } from "@/components/domain/sky-lines"
import { formatNight } from "@/lib/format"
import { LOCALES, m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { ProjectPage } from "./project-page"

const P = "11111111-1111-1111-1111-111111111111"
const TZ = "Europe/Amsterdam"
const TEST_MS = 30_000

const summary: ProjectSummary = { id: P, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 2 }

const INPUTS: ProjectInputs_Serialize = {
  desired: { projectId: P, revision: 4, lifecycle: "open", settings: { mode: "symlinks", keywords: null, profileId: null, parent: { encoding: "unix-bytes", payload: [47], display: "/" } }, groups: [], sessions: [], captures: [] },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
  heldFrames: [],
}

const criteria: PlanCriteria = { minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "min_separation", minSeparationDeg: 40 }, minDurationMinutes: 60 }

const SITES: PlanningSites = {
  sites: [
    { id: "backyard", name: "Backyard", latitudeDeg: 52, longitudeDeg: 5, elevationM: null, obstructionFloorDeg: 0, timeZone: TZ, revision: 1, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z" },
    { id: "remote", name: "Remote site", latitudeDeg: 38, longitudeDeg: -8, elevationM: null, obstructionFloorDeg: 0, timeZone: "Europe/Lisbon", revision: 1, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z" },
  ],
  defaultSiteId: null,
  settingsRevision: 1,
}

const site = (id: string) => ({ id, name: SITES.sites.find((s) => s.id === id)!.name, revision: 1, latitudeDeg: 52, longitudeDeg: 5, elevationM: null, obstructionFloorDeg: 0 })

/** `planning_target_rows` scoped to the Project: the night's basis, Moon and darkness at `siteId`, or `no_site` without one. */
function nightPage(siteId: string | null): TargetsPage_Serialize {
  const base = { needsCatalogueOrPreset: false, total: 0, rows: [], rigs: [], bands: [], storedCriteria: null }
  if (!siteId) return { ...base, basis: null, moon: null, darkness: null, bandSeparations: [], planningUnavailable: "no_site" }
  return {
    ...base,
    basis: { site: site(siteId), timeZone: TZ, night: "2026-12-09", nightStartUtc: "2026-12-09T12:00:00Z", nightEndUtc: "2026-12-10T12:00:00Z", criteria, method: "m" },
    moon: { illumination: 0.42, phase: "waxing_crescent", ageDays: 6.8, riseUtc: null, setUtc: "2026-12-09T21:00:00Z" },
    darkness: { startUtc: "2026-12-09T17:30:00Z", endUtc: "2026-12-10T05:30:00Z", startLocal: "", endLocal: "" },
    bandSeparations: [],
    planningUnavailable: null,
  }
}

const win = (night: string, startUtc: string, endUtc: string, minutes: number, peak: number) => ({
  key: `${night}-${startUtc}`,
  startUtc,
  endUtc,
  startLocal: "",
  endLocal: "",
  timeZone: TZ,
  durationMinutes: minutes,
  night,
  siteName: "Backyard",
  peakAltitudeDeg: peak,
})

function planning(siteId: string): ProjectPlanning_Serialize {
  return {
    projectId: P,
    projectName: "NGC 7000 HOO",
    revision: 4,
    site: site(siteId),
    timeZone: TZ,
    unavailableReason: null,
    planner: { projectId: P, projectName: "NGC 7000 HOO", targetIds: ["t-ngc7000", "t-m31"], rigIds: ["rig"] },
    subjects: [
      {
        subjectId: "s-ngc7000",
        targetId: "t-ngc7000",
        designation: "NGC 7000",
        name: null,
        mosaic: false,
        panels: [],
        gaps: [
          {
            goal: { id: "g-ha", subjectId: "s-ngc7000", kind: "integration", channel: "Ha", goalSeconds: 36_000 },
            inProject: { label: "in project", tally: { frames: 0, seconds: 0, unknownExposureFrames: 0, unknownImageTypeFrames: 0 } },
            captured: { label: "captured", tally: { frames: 111, seconds: 33_300, unknownExposureFrames: 0, unknownImageTypeFrames: 0 } },
            remaining: { kind: "integration", seconds: 36_000 },
            met: false,
          },
        ],
        windows: {
          basis: { targetId: "t-ngc7000", targetRevision: 1, designation: "NGC 7000", site: site(siteId), timeZone: TZ, criteria, method: "m" },
          unavailableReason: null,
          nights: [
            { night: "2026-12-09", windows: [win("2026-12-09", "2026-12-09T17:40:00Z", "2026-12-09T21:10:00Z", 210, 71)], noWindowReason: null },
            { night: "2026-12-10", windows: [win("2026-12-10", "2026-12-10T17:40:00Z", "2026-12-10T21:00:00Z", 200, 70)], noWindowReason: null },
          ],
        },
      },
      {
        subjectId: "s-m31",
        targetId: "t-m31",
        designation: "M 31",
        name: "Andromeda",
        mosaic: false,
        panels: [],
        gaps: [],
        windows: {
          basis: { targetId: "t-m31", targetRevision: 1, designation: "M 31", site: site(siteId), timeZone: TZ, criteria, method: "m" },
          unavailableReason: null,
          nights: [
            { night: "2026-12-09", windows: [], noWindowReason: "moon_excluded" },
            { night: "2026-12-10", windows: [], noWindowReason: "moon_excluded" },
          ],
        },
      },
    ],
  }
}

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    const answer = answers[command]
    if (answer) return answer(fields)
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
      case "library_list_locations":
      case "archive_destinations":
      case "library_list_operations":
      case "prepare_profiles":
      case "project_previous_items":
        return []
      case "project_list":
        return [summary]
      case "project_inputs":
        return INPUTS
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "planning_list_sites":
        return SITES
      case "planning_target_rows":
        return nightPage(((fields.query as { siteId?: string | null }).siteId ?? null) as string | null)
      case "planning_project_windows":
        return planning((fields.query as { siteId: string }).siteId)
      default:
        return null
    }
  })
  return { calls, sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
  return { history }
}

const planningHeading = () => screen.findByRole("heading", { name: new RegExp(`^${m.project_planning()}\\d*$`) })

const box = async () => {
  await planningHeading()
  // The tab body's first read swaps the page around the box once (loading, then loaded); let the mocked reads land.
  await act(() => new Promise((resolve) => setTimeout(resolve, 30)))
  // Its name carries the subject count once the windows land.
  const heading = await planningHeading()
  return heading.closest("section") ?? heading.parentElement!.parentElement!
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
  act(() => setLocale("en-GB"))
  act(() => pickPlanningSite(null))
})

/** The Project page with `siteId` already picked as the planning site, as Targets or the box leaves it. */
function renderPicked(siteId: string, url = `/projects/${P}`) {
  act(() => pickPlanningSite(siteId))
  return renderAt(url)
}

describe("Planning box", { timeout: TEST_MS }, () => {
  it("shows tonight's Moon and darkness, each subject's windows and goal gaps at the picked site in both locales", async () => {
    for (const locale of LOCALES as readonly ("en-GB" | "pt-BR")[]) {
      act(() => setLocale(locale))
      const { sent } = host()
      renderPicked("backyard")
      const planningBox = await box()
      const ngc = await within(planningBox).findByRole("row", { name: /NGC 7000/ })
      expect(within(ngc).getByText(m.home_window_peak({ range: siteTimeRange("2026-12-09T17:40:00Z", "2026-12-09T21:10:00Z", TZ), altitude: "71" }))).toBeInTheDocument()
      expect(within(ngc).getByText(m.project_next_window_line({ night: formatNight("2026-12-10"), range: siteTimeRange("2026-12-10T17:40:00Z", "2026-12-10T21:00:00Z", TZ) }))).toBeInTheDocument()
      expect(within(ngc).getByText(m.project_gap_channel_left({ channel: "Ha", amount: "10h" }))).toBeInTheDocument()
      const m31 = within(planningBox).getByRole("row", { name: /Andromeda/ })
      expect(within(m31).getAllByText(m.targets_no_window_moon())).toHaveLength(2)
      expect(within(m31).getByText(m.projects_no_goals())).toBeInTheDocument()
      expect(within(planningBox).getByText(siteTimeRange("2026-12-09T17:30:00Z", "2026-12-10T05:30:00Z", TZ), { exact: false })).toBeInTheDocument()
      expect(within(planningBox).getByText(/42%/)).toBeInTheDocument()
      expect(within(planningBox).getByText(m.tonight_moon_sets({ time: siteTime("2026-12-09T21:00:00Z", TZ) }), { exact: false })).toBeInTheDocument()
      // The windows are read for the basis the Moon and darkness came from: the picked site, its tonight and Home's criteria.
      await waitFor(() => expect(sent("planning_project_windows").at(-1)?.args.query).toEqual({ projectId: P, siteId: "backyard", firstNight: "2026-12-09", nights: 7, criteria }))
      expect(sent("planning_target_rows").at(-1)?.args.query).toMatchObject({ projectId: P, siteId: "backyard", limit: 1 })
      cleanup()
      clearMocks()
    }
  })

  it("recomputes at another site and opens the Planner at it", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    const { history } = renderPicked("backyard")
    const planningBox = await box()
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    await user.click(within(planningBox).getByRole("combobox", { name: m.plan_site() }))
    await user.click(await screen.findByRole("option", { name: "Remote site" }))
    await waitFor(() => expect(sent("planning_project_windows").at(-1)?.args.query).toMatchObject({ siteId: "remote" }))
    await user.click(within(planningBox).getByRole("button", { name: m.target_open_planner() }))
    await waitFor(() => expect(history.location.pathname).toBe("/targets"))
    expect(history.location.search).toContain(`project=${P}`)
    expect(history.location.search).toContain("site=remote")
  })

  it("honours ?site= on a fresh link, shares it, and keeps the URL in step when picking again", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    const shared = renderHook(() => usePlanningSite())
    const { history } = renderAt(`/projects/${P}?site=remote`)
    const planningBox = await box()
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    expect(sent("planning_target_rows").every((c) => (c.args.query as { siteId: string | null }).siteId === "remote")).toBe(true)
    expect(sent("planning_project_windows").at(-1)?.args.query).toMatchObject({ siteId: "remote" })
    expect(shared.result.current).toBe("remote")
    await user.click(within(planningBox).getByRole("combobox", { name: m.plan_site() }))
    await user.click(await screen.findByRole("option", { name: "Backyard" }))
    await waitFor(() => expect(sent("planning_project_windows").at(-1)?.args.query).toMatchObject({ siteId: "backyard" }))
    expect(history.location.search).toContain("site=backyard")
    expect(shared.result.current).toBe("backyard")
  })

  it("names the missing site and computes nothing without one", async () => {
    const { sent } = host({ planning_list_sites: () => ({ ...SITES, sites: [] }) })
    renderAt(`/projects/${P}`)
    const planningBox = await box()
    expect(await within(planningBox).findByText(m.home_no_site_yet())).toBeInTheDocument()
    expect(planningBox.querySelector('[data-slot="empty"]')).toBeNull()
    expect(within(planningBox).getByText(m.home_no_site_yet()).closest("[role=status]")).not.toBeNull()
    expect(within(planningBox).getByRole("button", { name: m.tonight_add_site() })).toBeInTheDocument()
    expect(sent("planning_project_windows")).toHaveLength(0)
  })

  it("names missing criteria with the way to set them", async () => {
    host({ planning_target_rows: () => ({ ...nightPage(null), planningUnavailable: "no_criteria" }) })
    renderPicked("backyard")
    const planningBox = await box()
    expect(await within(planningBox).findByText(m.home_no_criteria_yet())).toBeInTheDocument()
    expect(within(planningBox).getByRole("button", { name: new RegExp(`^${m.home_set_criteria()}`) })).toBeInTheDocument()
  })

  it("shows a failed read with Retry, and Retry reads again", async () => {
    const user = userEvent.setup()
    let failing = true
    const { sent } = host({
      planning_project_windows: (args) => {
        if (failing) throw { code: "persistence_failure", message: "catalog unreadable" }
        return planning((args.query as { siteId: string }).siteId)
      },
    })
    renderPicked("backyard")
    const planningBox = await box()
    const alert = await within(planningBox).findByRole("alert")
    failing = false
    await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
    expect(await within(planningBox).findByRole("row", { name: /NGC 7000/ })).toBeInTheDocument()
    expect(sent("planning_project_windows").length).toBeGreaterThanOrEqual(2)
  })

  it("shows a loading state while the windows are read", async () => {
    host({ planning_project_windows: () => new Promise(() => {}) })
    renderPicked("backyard")
    const planningBox = await box()
    expect(await within(planningBox).findByRole("status")).toHaveTextContent(m.common_loading())
  })
})

const CRITERIA_RECORD = { criteria, revision: 3 }

describe("Planning box after review", { timeout: TEST_MS }, () => {
  it("picks tonight's best window the way the library does: longest, then highest peak, then earliest", async () => {
    host({
      planning_project_windows: (args) => {
        const p = planning((args.query as { siteId: string }).siteId)
        const ngc = p.subjects[0]!.windows!
        ngc.nights[0]!.windows = [win("2026-12-09", "2026-12-09T17:40:00Z", "2026-12-09T21:10:00Z", 210, 71), win("2026-12-09", "2026-12-10T01:00:00Z", "2026-12-10T04:30:00Z", 210, 85)]
        return p
      },
    })
    renderPicked("backyard")
    const ngc = await within(await box()).findByRole("row", { name: /NGC 7000/ })
    expect(within(ngc).getByText(m.home_window_peak({ range: siteTimeRange("2026-12-10T01:00:00Z", "2026-12-10T04:30:00Z", TZ), altitude: "85" }))).toBeInTheDocument()
  })

  it("offers the saved sites when none is the default, and plans at the one picked", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    renderAt(`/projects/${P}`)
    const planningBox = await box()
    const picker = await within(planningBox).findByRole("combobox", { name: m.plan_site() })
    expect(within(planningBox).queryByRole("button", { name: m.tonight_add_site() })).toBeNull()
    expect(sent("planning_project_windows")).toHaveLength(0)
    await user.click(picker)
    await user.click(await screen.findByRole("option", { name: "Backyard" }))
    expect(await within(planningBox).findByRole("row", { name: /NGC 7000/ })).toBeInTheDocument()
    expect(sent("planning_project_windows").at(-1)?.args.query).toMatchObject({ siteId: "backyard" })
  })

  it("carries the planning site to the page's Planner and back from Targets (J20 S7)", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    const { history } = renderAt(`/projects/${P}`)
    const planningBox = await box()
    await user.click(await within(planningBox).findByRole("combobox", { name: m.plan_site() }))
    await user.click(await screen.findByRole("option", { name: "Remote site" }))
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    // The page's own Planner button, not the box's.
    const header = screen.getByRole("heading", { level: 1 }).closest("header") ?? document.body
    await user.click(within(header).getByRole("button", { name: m.project_planner() }))
    await waitFor(() => expect(history.location.pathname).toBe("/targets"))
    expect(history.location.search).toContain("site=remote")
    // Targets picks Backyard; the plain Project URL then plans there.
    act(() => pickPlanningSite("backyard"))
    act(() => history.push(`/projects/${P}`))
    const back = await box()
    await within(back).findByRole("row", { name: /NGC 7000/ })
    expect(sent("planning_project_windows").at(-1)?.args.query).toMatchObject({ siteId: "backyard" })
    expect(within(back).getByRole("combobox", { name: m.plan_site() })).toHaveTextContent("Backyard")
  })

  it("shows a failed site list with Retry, and Retry brings the picker back", async () => {
    const user = userEvent.setup()
    let failing = true
    const { sent } = host({
      planning_list_sites: () => {
        if (failing) throw { code: "persistence_failure", message: "catalog unreadable" }
        return SITES
      },
    })
    renderPicked("backyard")
    const planningBox = await box()
    const alert = await within(planningBox).findByRole("alert")
    failing = false
    await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
    expect(await within(planningBox).findByRole("combobox", { name: m.plan_site() })).toBeInTheDocument()
    expect(sent("planning_list_sites").length).toBeGreaterThanOrEqual(2)
  })

  it("shows a failed criteria read with Retry and opens the editor once they arrive", async () => {
    const user = userEvent.setup()
    let failing = true
    host({
      planning_target_rows: () => ({ ...nightPage(null), planningUnavailable: "no_criteria" }),
      planning_home_criteria: () => {
        if (failing) throw { code: "persistence_failure", message: "catalog unreadable" }
        return CRITERIA_RECORD
      },
    })
    renderPicked("backyard")
    const planningBox = await box()
    const alert = await within(planningBox).findByRole("alert")
    const setCriteria = within(planningBox).getByRole("button", { name: new RegExp(`^${m.home_set_criteria()}`) })
    expect(setCriteria).toHaveAttribute("aria-disabled", "true")
    failing = false
    await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(setCriteria).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(setCriteria)
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
  })

  it("keeps keyboard focus on the site picker after a site change", async () => {
    const user = userEvent.setup()
    const { sent } = host()
    renderPicked("backyard")
    const planningBox = await box()
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    within(planningBox).getByRole("combobox", { name: m.plan_site() }).focus()
    await user.keyboard("{Enter}")
    await screen.findByRole("option", { name: "Remote site" })
    await user.keyboard("{ArrowDown}{Enter}")
    await waitFor(() => expect(sent("planning_project_windows").at(-1)?.args.query).toMatchObject({ siteId: "remote" }))
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    expect(document.activeElement).toBe(within(planningBox).getByRole("combobox", { name: m.plan_site() }))
  })

  it("sits above the steps on every tab, and a failed Sessions read leaves it in place", async () => {
    host({
      project_inputs: () => {
        throw { code: "persistence_failure", message: "catalog unreadable" }
      },
    })
    renderPicked("backyard", `/projects/${P}?stage=calibrate`)
    const planningBox = await box()
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    const steps = screen.getByRole("tablist", { name: m.project_views() })
    expect(planningBox.compareDocumentPosition(steps) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    cleanup()
    renderPicked("backyard", `/projects/${P}`)
    expect(await within(await box()).findByRole("row", { name: /NGC 7000/ })).toBeInTheDocument()
  })
})

describe("Planning box after the owner's review (B3, B4, B5)", { timeout: TEST_MS }, () => {
  /** `planning` with the subjects' windows replaced: each entry is one subject's `windows` field. */
  const withWindows = (siteId: string, sets: ProjectPlanning_Serialize["subjects"][number]["windows"][]) => {
    const base = planning(siteId)
    const template = base.subjects[1]!
    return { ...base, subjects: sets.map((windows, i) => ({ ...template, subjectId: `s-${i}`, designation: `T${i}`, name: `Subject ${i}`, windows })) }
  }
  const basis = planning("backyard").subjects[1]!.windows!.basis
  const nights = (reason: NoWindowReason, laterReason: NoWindowReason = reason) => ({
    basis,
    unavailableReason: null,
    nights: [
      { night: "2026-12-09", windows: [], noWindowReason: reason },
      { night: "2026-12-10", windows: [], noWindowReason: laterReason },
      { night: "2026-12-11", windows: [], noWindowReason: laterReason },
    ],
  })
  const cells = (row: HTMLElement) => within(row).getAllByRole("cell")

  it("names darkness and the Moon once each in the site block", async () => {
    host()
    renderPicked("backyard")
    const planningBox = await box()
    await within(planningBox).findByRole("row", { name: /NGC 7000/ })
    expect(within(planningBox).getAllByText(m.plan_dark(), { exact: true })).toHaveLength(1)
    expect(within(planningBox).getAllByText(m.tonight_moon(), { exact: true })).toHaveLength(1)
  })

  it("gives Tonight its reason as plain text, with no unexplained ? icon", async () => {
    host({ planning_project_windows: () => withWindows("backyard", [nights("moon_excluded"), { basis, unavailableReason: null, nights: [] }]) })
    renderPicked("backyard")
    const planningBox = await box()
    const moon = await within(planningBox).findByRole("row", { name: /Subject 0/ })
    expect(cells(moon)[0]).toHaveTextContent(m.targets_no_window_moon())
    const empty = within(planningBox).getByRole("row", { name: /Subject 1/ })
    expect(cells(empty)[0]).toHaveTextContent(m.project_none_tonight())
    expect(planningBox.querySelector("svg.lucide-circle-help")).toBeNull()
  })

  it("says No windows only when the object never rises above the limit, and the short reason otherwise", async () => {
    host({
      planning_project_windows: () =>
        withWindows("backyard", [nights("target_never_above"), nights("moon_excluded"), nights("target_never_above", "never_dark"), { basis, unavailableReason: "target_coordinates_unknown", nights: [] }, null]),
    })
    renderPicked("backyard")
    const planningBox = await box()
    const next = async (i: number) => cells(await within(planningBox).findByRole("row", { name: new RegExp(`Subject ${i}`) }))[1]
    expect(await next(0)).toHaveTextContent(m.project_no_windows())
    expect(await next(1)).toHaveTextContent(m.targets_no_window_moon())
    expect(await next(1)).not.toHaveTextContent(m.project_no_windows())
    expect(await next(2)).toHaveTextContent(m.targets_no_window_never_dark())
    expect(await next(3)).toHaveTextContent(m.tonight_no_coordinates())
    expect(await next(4)).toHaveTextContent(m.project_reason_no_site())
  })
})
