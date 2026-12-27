/**
 * Home's Tonight and calendar (PLAN-FR-11, PLAN-FR-12; D-W88, D-W89), as the
 * library computes them at the default site under Home's stored criteria.
 * Home words and links them; it never grades a goal or places a night.
 *
 * - Tonight: every unfinished goal of an open Project, best first, with its
 *   band grade and best window, or why it has no grade. When no goal suits
 *   tonight, a note above the table says when one next does.
 * - Calendar: tonight through the end of the fifth week from the start of
 *   this week (the locale's first day), one `planning_calendar` read. Each
 *   night shows its Moon, its hours of darkness, the goals it suits and the
 *   Targets in its plan, and its card lists those goals, best first, the
 *   goals the Moon rules out and the Targets in the plan by name.
 *
 * Both read `no_site` or `criteria_unreadable` while the default site or Home's
 * criteria are missing. Tonight offers to set them; the calendar under it
 * names the same gap without a second set of buttons. A night's plan comes
 * as Target ids; their designations come from the My targets read at the
 * same site, and a planned Target outside My targets is named by its own
 * `targets_get` read, one per id, cached. The id stands in until that read
 * answers or when it fails.
 */
import { useQueries, useQuery } from "@tanstack/react-query"
import { FolderPlus, MapPin, SlidersHorizontal } from "lucide-react"
import type {
  CalendarNight_Serialize,
  GoalGrade_Serialize,
  HomePlanningUnavailable,
  HomeProject,
  MoonPhase as MoonPhaseName,
  NextGoodNight_Serialize,
  NightMoon_Serialize,
  Tonight_Serialize,
  Ungraded,
  WindowUnavailableReason,
} from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton, ActionMenu } from "@/components/app/actions"
import { BoxEmpty, BoxTable } from "@/components/app/box"
import type { Column, StepLink } from "@/components/app/contracts"
import { KeyValueList, type KeyValueItem } from "@/components/app/data"
import { ActionError, EmptyState, Notice, UnknownValue } from "@/components/app/feedback"
import { nightsLeftText } from "@/components/domain/deadline-fields"
import { GradeBadges } from "@/components/domain/grade-badges"
import { type CalendarNight, moonPhrase, NightCalendar } from "@/components/domain/night-calendar"
import { MOON_LIMITS } from "@/components/domain/moon-penalty"
import { type MoonTonight, MoonPenaltyLegend, MoonPenaltyNight, siteTime, siteTimeRange } from "@/components/domain/sky-lines"
import { formatCount, formatList, formatNight } from "@/lib/format"
import { getLocale, type MessageRef, type Messages, msg } from "@/lib/i18n"
import { dayInWeek, WEEK_START } from "@/lib/week"
import { libraryQuery } from "@/api/query"
import { ROWS } from "./ingestions"
import { readFailureText } from "@/components/app/run-result"
import { calendarQuery } from "./queries"

type Follow = (link: StepLink) => void

/** The calendar's weeks, from the start of this week (PLAN-FR-12). */
const CALENDAR_WEEKS = 5

const targetLink = (targetId: string): StepLink => ({ to: "/targets/$targetId", params: { targetId } })
const projectLink = (projectId: string): StepLink => ({ to: "/projects/$projectId", params: { projectId } })

/** Targets set to a night: no `night` for tonight, as Targets reads an absent night (PLAN-TGT-FR-16). */
function targetsLink(night: string, tonight: string): StepLink {
  return { to: "/targets", search: night === tonight ? {} : { night } }
}

/**
 * What the library could not compute without: the default site first, then
 * Home's criteria. Tonight passes the ways to set them; the calendar under
 * it names the same gap without repeating Tonight's buttons.
 */
function PlanningUnavailable({ reason, follow, onSetCriteria }: { reason: HomePlanningUnavailable; follow?: Follow; onSetCriteria?: () => void }) {
  const m = useMessages()
  if (reason === "no_site") {
    const action = follow ? <ActionButton action={{ id: "add-site", label: m.tonight_add_site(), run: () => follow({ to: "/settings/sites" }) }} /> : undefined
    return <EmptyState icon={MapPin} title={m.home_no_site_darkness()} action={action} />
  }
  const action = onSetCriteria ? <ActionButton action={{ id: "set-criteria", label: m.home_set_criteria(), run: onSetCriteria }} /> : undefined
  return <EmptyState icon={SlidersHorizontal} title={m.home_criteria_unreadable()} action={action} />
}

// Goals ------------------------------------------------------------------------

/** "M 31 · Ha": the goal's subject and channel. */
function goalName(m: Messages, g: GoalGrade_Serialize): string {
  return m.home_goal_item({ subject: g.designation, channel: g.channel ?? m.palette_session_no_filter() })
}

const NO_POSITION: Record<WindowUnavailableReason, (m: Messages) => string> = {
  target_coordinates_unknown: (m) => m.tonight_no_coordinates(),
  unsupported_coordinate_frame: (m) => m.targets_reason_unsupported_frame(),
}

/** Why a goal has no grade, in the user's words. */
function ungradedReason(m: Messages, ungraded: Ungraded): string | undefined {
  return ungraded.kind === "no_band" ? undefined : NO_POSITION[ungraded.reason](m)
}

/** Best first, for sorting by grade: good, marginal, poor, then ungraded. */
const GRADE_RANK = { good: 0, marginal: 1, poor: 2 } as const

/** The note above Tonight's goals when none suits tonight; none when one does. */
function nextGoodNightNote(m: Messages, next: NextGoodNight_Serialize | null): string | null {
  switch (next?.state) {
    case "night":
      return m.home_no_goals_suit_next({ date: formatNight(next.night) })
    case "none_within":
      return m.home_no_goals_suit_within({ count: next.nights, n: formatCount(next.nights) })
    case "no_gradable_goal":
      return m.home_no_gradable_goal()
    default:
      return null
  }
}

/**
 * Tonight's darkness and Moon as the library computed them, shown with or
 * without goals. A computed night (a site zone) with no darkness never
 * reaches the darkness threshold; an uncomputed night shows neither row.
 */
function skyList(m: Messages, tonight: Tonight_Serialize) {
  const zone = tonight.timeZone
  if (!zone) return null
  const items: KeyValueItem[] = [
    { label: m.plan_dark(), value: tonight.darkness ? siteTimeRange(tonight.darkness.startUtc, tonight.darkness.endUtc, zone) : m.calendar_never_dark() },
    ...(tonight.moon ? [{ label: m.tonight_moon(), value: moonText(m, moonTonight(tonight.moon), zone) }] : []),
  ]
  if (tonight.goals.some((g) => g.moonPenalty)) items.push({ label: m.moon_penalty_label(), value: <MoonPenaltyLegend limits={MOON_LIMITS} /> })
  return <KeyValueList className="border-b px-3 py-2" items={items} />
}

/** Tonight's goals, graded by the library (PLAN-FR-11), and when the next good night is. */
export function TonightGoals({ tonight, projects = [], follow, onSetCriteria }: { tonight: Tonight_Serialize; projects?: HomeProject[]; follow: Follow; onSetCriteria?: () => void }) {
  const m = useMessages()
  if (tonight.unavailableReason) return <PlanningUnavailable reason={tonight.unavailableReason} follow={follow} onSetCriteria={onSetCriteria} />
  const sky = skyList(m, tonight)
  if (tonight.goals.length === 0) {
    // PRJ-FR-22: "Add a Goal" lists the open Projects. shortcut: no Project page opens its add-goal dialog from a link yet, so a pick opens the Project's Sessions step, where each subject adds goals; link the dialog when one exists. With no open Project the way in is a new Project.
    const action =
      projects.length > 0 ? (
        <ActionMenu label={m.home_add_a_goal()} items={projects.map((p) => ({ id: `add-goal-${p.project.id}`, label: p.project.name, run: () => follow({ to: "/projects/$projectId", params: { projectId: p.project.id }, search: { stage: "sessions" } }) }))} />
      ) : (
        <ActionButton action={{ id: "new-project", label: m.newproject_open_ellipsis(), opensDialog: true, run: () => follow({ to: "/projects", search: { new: "open" } }) }} />
      )
    // The sky list sits above; the empty state centres in the room left under it.
    return (
      <BoxEmpty above={sky}>
        <EmptyState icon={FolderPlus} title={m.home_no_unfinished_goals()} action={action} />
      </BoxEmpty>
    )
  }
  const note = nextGoodNightNote(m, tonight.nextGoodNight)
  const darkness = tonight.darkness ? { start: tonight.darkness.startUtc, end: tonight.darkness.endUtc } : null
  const columns: Column<GoalGrade_Serialize>[] = [
    {
      id: "goal",
      header: m.home_column_goal(),
      rowHeader: true,
      truncate: true,
      sortValue: (g) => goalName(m, g),
      // The library ranks a subject with a nearer deadline first; the row says why.
      cell: (g) => (g.deadline && g.deadline.state !== "passed" ? <>{goalName(m, g)}<br /><span>{nightsLeftText(m, g.deadline)}</span></> : goalName(m, g)),
    },
    {
      id: "grade",
      header: m.home_column_grade(),
      sortValue: (g) => (g.grade ? GRADE_RANK[g.grade] : 3),
      cell: (g) =>
        g.grade && g.band ? (
          <GradeBadges grades={[{ band: g.band, grade: g.grade }]} />
        ) : (
          <UnknownValue label={m.home_not_graded()} reason={g.ungraded ? ungradedReason(m, g.ungraded) : undefined} />
        ),
    },
    {
      id: "window",
      header: m.tonight_window(),
      align: "right",
      sortValue: (g) => g.window?.startUtc ?? null,
      cell: (g) => {
        const w = g.window
        if (!w) return <UnknownValue label="–" />
        const range = siteTimeRange(w.startUtc, w.endUtc, w.timeZone)
        const times = w.peakAltitudeDeg === null ? range : m.home_window_peak({ range, altitude: formatCount(Math.round(w.peakAltitudeDeg)) })
        const strip = <MoonPenaltyNight series={g.moonPenalty} darkness={darkness} timeZone={w.timeZone} costs />
        if (g.moonSeparationDeg === null) return <>{times}<br />{strip}</>
        return (
          <>
            {times}
            <br />
            <span>{m.plan_moon_away({ separation: Math.round(g.moonSeparationDeg) })}</span>
            <br />
            {strip}
          </>
        )
      },
    },
  ]
  return (
    <>
      {/* The note is the Box's top bar: an inline info bar meeting the Box edges, above the table. */}
      {note ? <Notice tone="info" title={note} className="rounded-none border-x-0 border-t-0" /> : null}
      {sky}
      <BoxTable
        label={m.home_tonight()}
        rows={tonight.goals.slice(0, ROWS)}
        columns={columns}
        getRowId={(g) => g.goalId}
        rowLabel={(g) => m.home_goal_in_project({ goal: goalName(m, g), project: g.projectName })}
        rowActions={(g) => [
          { id: "target", label: m.project_open_target(), run: () => follow(targetLink(g.targetId)) },
          { id: "project", label: m.target_open_project(), run: () => follow(projectLink(g.projectId)) },
        ]}
        onRowClick={(g) => follow(targetLink(g.targetId))}
        empty={m.home_no_unfinished_goals()}
      />
    </>
  )
}

// Calendar ---------------------------------------------------------------------

const PHASE: Record<MoonPhaseName, MessageRef> = {
  new: msg("tonight_moon_phase_new"),
  waxing_crescent: msg("tonight_moon_phase_waxing_crescent"),
  first_quarter: msg("tonight_moon_phase_first_quarter"),
  waxing_gibbous: msg("tonight_moon_phase_waxing_gibbous"),
  full: msg("tonight_moon_phase_full"),
  waning_gibbous: msg("tonight_moon_phase_waning_gibbous"),
  last_quarter: msg("tonight_moon_phase_last_quarter"),
  waning_crescent: msg("tonight_moon_phase_waning_crescent"),
}

/** The phases from New Moon up to Full Moon: the lit limb is on the right. */
const WAXING: ReadonlySet<MoonPhaseName> = new Set(["new", "waxing_crescent", "first_quarter", "waxing_gibbous"])

/** The library's Moon as the night visuals take it: a percentage, the phase's name, rise and set. */
function moonTonight(moon: NightMoon_Serialize): MoonTonight {
  return { illuminationPct: moon.illumination === null ? null : Math.round(moon.illumination * 100), phase: PHASE[moon.phase], rise: moon.riseUtc, set: moon.setUtc }
}

/** "Moon 40% Waxing gibbous · rises 21:40 CET · no moonset". */
function moonText(m: Messages, moon: MoonTonight, timeZone: string): string {
  return [
    moonPhrase(m, moon),
    moon.rise ? m.tonight_moon_rises({ time: siteTime(moon.rise, timeZone) }) : m.tonight_moon_no_rise(),
    moon.set ? m.tonight_moon_sets({ time: siteTime(moon.set, timeZone) }) : m.tonight_moon_no_set(),
  ].join(" · ")
}

/** Tonight through the last night of the calendar's fifth week. */
function calendarSpan(tonight: string): { firstNight: string; nights: number } {
  return { firstNight: tonight, nights: CALENDAR_WEEKS * 7 - dayInWeek(tonight, WEEK_START[getLocale()]) }
}

/**
 * Home's calendar (PLAN-FR-12) from tonight, the site-local evening date
 * Tonight names. Without that date the library computed nothing for
 * Tonight, so `reason` (Tonight's own) stands for the calendar too: both
 * read the one default site and Home's one set of criteria.
 */
export function HomeCalendar({ tonight, reason }: { tonight: string | null; reason: HomePlanningUnavailable | null }) {
  const m = useMessages()
  const span = tonight ? calendarSpan(tonight) : null
  const calendar = useQuery({ ...calendarQuery(span?.firstNight ?? "", span?.nights ?? 0), enabled: span !== null })
  const data = calendar.data
  const siteId = data?.site?.id ?? null
  const planned = data?.nights.some((n) => n.plannedTargets.length > 0) ?? false
  const plannedRows = useQuery({ ...libraryQuery("planningTargetRows", { show: "my_targets", siteId, night: null, limit: null }), enabled: planned && siteId !== null })
  const known = new Map((plannedRows.data?.rows ?? []).map((r) => [r.target.id, r.target.designation]))
  // Ids the plans name that My targets lacks, once, in first-seen order.
  const missing = plannedRows.data ? [...new Set((data?.nights ?? []).flatMap((n) => n.plannedTargets))].filter((id) => !known.has(id)) : []
  const extra = useQueries({ queries: missing.map((id) => libraryQuery("targetsGet", id, null)) })
  if (!tonight) return reason ? <PlanningUnavailable reason={reason} /> : null
  if (calendar.error) return <ActionError message={readFailureText(m, calendar.error)} onRetry={() => void calendar.refetch()} />
  if (!data) return null
  if (data.unavailableReason) return <PlanningUnavailable reason={data.unavailableReason} />
  const { site, timeZone } = data
  // The library computes nights only at a site, so a reply with nights names it.
  if (!site || !timeZone) return <PlanningUnavailable reason="no_site" />
  const names = (goals: GoalGrade_Serialize[]) => (goals.length === 0 ? "–" : formatList(goals.map((g) => goalName(m, g))))
  const designations = new Map(known)
  missing.forEach((id, i) => {
    const name = extra[i]?.data?.row.target.designation
    if (name) designations.set(id, name)
  })
  // A night's plan in schedule order; its names wait on their read.
  const plannedNames = (ids: string[]) => {
    if (ids.length === 0) return "–"
    if (plannedRows.error) return <ActionError message={readFailureText(m, plannedRows.error)} onRetry={() => void plannedRows.refetch()} />
    if (!plannedRows.data) return <UnknownValue label={m.calendar_plan_unknown()} />
    // Every planned Target is listed: one not yet named, or whose read failed, shows its id.
    return formatList(ids.map((id) => designations.get(id) ?? id))
  }
  const nights = data.nights.map((n: CalendarNight_Serialize): CalendarNight => {
    const moon = moonTonight(n.moon)
    return {
      night: n.night,
      moon,
      waxing: WAXING.has(n.moon.phase),
      darkS: n.darkness ? n.darkSeconds : null,
      goals: n.suitedGoals.length,
      planned: n.plannedTargets.length,
      link: targetsLink(n.night, tonight),
      card: (
        <KeyValueList
          items={[
            { label: m.plan_dark(), value: n.darkness ? siteTimeRange(n.darkness.startUtc, n.darkness.endUtc, timeZone) : m.calendar_never_dark() },
            { label: m.tonight_moon(), value: moonText(m, moon, timeZone) },
            { label: m.calendar_legend_goals(), value: names(n.suitedGoals) },
            { label: m.home_moon_rules_out(), value: names(n.moonRuledOutGoals) },
            { label: m.calendar_legend_planned(), value: plannedNames(n.plannedTargets) },
          ]}
        />
      ),
    }
  })
  return (
    <>
      <NightCalendar label={m.home_calendar_label({ site: site.name })} today={tonight} nights={nights} />
    </>
  )
}
