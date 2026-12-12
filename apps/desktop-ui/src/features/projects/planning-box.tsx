/**
 * The Project page's Planning box (065 PRJ-FR-07, J20 S7): planning for the
 * Project's own subjects, above its steps on every tab.
 *
 * - The header line: the planning site (the default until the user picks
 *   another here or on Targets; `planning-site.ts`), tonight's darkness
 *   window and the Moon. The site row stays mounted while the box reads.
 * - One row per subject: its best window tonight, its next window after
 *   tonight, and what its goals still need, in the subject's order. Panel
 *   goals of a mosaic follow under their panel's name.
 * - Open in Planner opens Targets on this Project, its rigs and the site.
 *
 * The library computes every value (`planning.ts`); the box only words them.
 * Without a site or Home's criteria it names the gap and the way to close
 * it; each failed read (the site list, the planning, Home's criteria) shows
 * the library's reason with its own Retry.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate, useSearch } from "@tanstack/react-router"
import { MapPin, SlidersHorizontal, Telescope } from "lucide-react"
import { useEffect, useState } from "react"
import { failureOf, type GoalGap, library, type NoWindowReason, type ObservingWindow_Serialize, type PlanningUnknownReason, type SubjectPlanning_Serialize } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable, Box } from "@/components/app/box"
import type { Action, Column } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { ActionError, EmptyState, TableSkeleton } from "@/components/app/feedback"
import { SitePicker } from "@/components/app/pickers"
import { failureMessage } from "@/components/app/run-result"
import { homeCriteriaQuery } from "@/components/domain/plan-criteria"
import { pickPlanningSite, usePlanningSite } from "@/components/domain/planning-site"
import { PlanCriteriaDialog } from "@/components/domain/plan-criteria-dialog"
import { DarkLine, MoonLine, moonOf, siteTimeRange } from "@/components/domain/sky-lines"
import type { DetailSection } from "@/components/templates/detail-page"
import { formatHours, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { PlanCriteriaOverrides } from "./plan-criteria-override"
import { type ProjectPlanningState, useProjectPlanning } from "./planning"
import { isLocked, type ProjectHeader } from "./queries"

type Search = Record<string, string | undefined>

const NO_WINDOW: Record<NoWindowReason, (m: Messages) => string> = {
  never_dark: (m) => m.targets_no_window_never_dark(),
  target_never_above: (m) => m.targets_no_window_too_low(),
  moon_excluded: (m) => m.targets_no_window_moon(),
  shorter_than_minimum: (m) => m.targets_no_window_short(),
  no_overlap: (m) => m.targets_no_window_no_overlap(),
  below_minimum_altitude: (m) => m.targets_no_window_below_minimum(),
}

const NO_POSITION = {
  target_coordinates_unknown: (m: Messages) => m.tonight_no_coordinates(),
  unsupported_coordinate_frame: (m: Messages) => m.targets_reason_unsupported_frame(),
}

/** The Planning box above the Project's steps (PRJ-FR-07), shared by every tab; the site is the shared planning site, the default while none is picked. */
export function PlanningLead({ header }: { header: ProjectHeader }) {
  const section = usePlanningSection(header)
  return (
    <Box id={section.id} level={2} title={section.title} count={section.count} actions={section.actions?.map((a) => <ActionButton key={a.id} action={a} />)}>
      {section.content}
    </Box>
  )
}

function usePlanningSection(header: ProjectHeader): DetailSection {
  const m = useMessages()
  const navigate = useNavigate()
  const search = useSearch({ strict: false }) as Search
  const shared = usePlanningSite()
  // An explicit ?site= wins over the shared pick and becomes it, so Targets opens at the same site.
  const picked = search.site ?? shared
  useEffect(() => {
    if (search.site) pickPlanningSite(search.site)
  }, [search.site])
  const state = useProjectPlanning(header.id, picked)
  const siteId = state.state === "ready" ? state.basis.site.id : picked
  const pick = (site: string | null) => {
    pickPlanningSite(site)
    // A link that names a site keeps the URL in step with the pick.
    if (search.site) void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: { ...search, site: site ?? undefined }, replace: true })
  }
  const planner: Action = {
    id: "planning-planner",
    label: m.target_open_planner(),
    icon: Telescope,
    run: () => void navigate({ to: "/targets", search: { project: header.id, rig: "project", ...(siteId ? { site: siteId } : {}) } }),
  }
  return {
    id: "planning",
    title: m.project_planning(),
    count: state.state === "ready" ? state.planning.subjects.length : undefined,
    actions: [planner],
    content: <PlanningBox header={header} state={state} siteId={siteId} onPick={pick} />,
  }
}

function PlanningBox({ header, state, siteId, onPick }: { header: ProjectHeader; state: ProjectPlanningState; siteId: string | null; onPick: (site: string | null) => void }) {
  const m = useMessages()
  const sites = useQuery(libraryQuery("planningListSites"))
  const navigate = useNavigate()
  const manage = () => void navigate({ to: "/settings/sites" })
  // The site row keeps its place, and the picker its node, through every state, so focus stays on it after a pick.
  const site = sites.error ? (
    <ActionError message={readFailure(m, sites.error)} onRetry={() => void sites.refetch()} />
  ) : sites.data ? (
    <SitePicker
      value={siteId ?? sites.data.defaultSiteId}
      sites={sites.data.sites}
      defaultSiteId={sites.data.defaultSiteId}
      onChange={(next) => onPick(next === sites.data.defaultSiteId ? null : next)}
      onManage={manage}
    />
  ) : null
  const ready = state.state === "ready" ? state : null
  const timeZone = ready ? (ready.planning.timeZone ?? ready.basis.timeZone) : null
  const items = [{ label: m.plan_site(), value: site }]
  if (ready && timeZone) {
    items.push({ label: m.plan_dark(), value: <DarkLine darkness={ready.darkness ? { start: ready.darkness.startUtc, end: ready.darkness.endUtc } : null} timeZone={timeZone} bare /> })
    if (ready.moon) items.push({ label: m.tonight_moon(), value: <MoonLine moon={moonOf(ready.moon)} timeZone={timeZone} bare /> })
  }
  return (
    <>
      <KeyValueList columns={2} items={items} />
      <PlanCriteriaOverrides projectId={header.id} locked={isLocked(header.lifecycle)} />
      {state.state === "loading" ? (
        <TableSkeleton rows={2} columns={4} label={m.common_loading()} />
      ) : state.state === "failed" ? (
        <ActionError message={readFailure(m, state.error)} onRetry={state.retry} />
      ) : state.state === "unavailable" ? (
        <Unavailable reason={state.reason} hasSites={(sites.data?.sites.length ?? 0) > 0} />
      ) : ready && timeZone ? (
        <SubjectsTable name={header.name} tonight={ready.basis.night} subjects={ready.planning.subjects} timeZone={timeZone} />
      ) : null}
    </>
  )
}

function readFailure(m: Messages, error: unknown): string {
  const failure = failureOf(error)
  return failure ? failureMessage(m, failure) : m.action_failure_unreachable()
}

/** What the library could not plan without: a site (picked in the site row, or added from it), then Home's criteria with the way to set them. */
function Unavailable({ reason, hasSites }: { reason: PlanningUnknownReason; hasSites: boolean }) {
  const m = useMessages()
  const client = useQueryClient()
  const criteria = useQuery(homeCriteriaQuery())
  const [editing, setEditing] = useState(false)
  if (reason !== "no_criteria") return <EmptyState icon={MapPin} title={hasSites ? m.project_planning_pick_site() : m.home_no_site_yet()} action={null} />
  const label = m.home_set_criteria()
  const setCriteria: Action = {
    id: "planning-set-criteria",
    label,
    opensDialog: true,
    unavailable: criteria.data ? undefined : { action: m.actions_blocked({ action: label }), reason: criteria.error ? m.project_planning_criteria_failed() : m.common_loading(), blockers: [] },
    run: () => setEditing(true),
  }
  return (
    <>
      <EmptyState icon={SlidersHorizontal} title={m.home_no_criteria_yet()} action={<ActionButton action={setCriteria} />} />
      {criteria.error ? <ActionError message={readFailure(m, criteria.error)} onRetry={() => void criteria.refetch()} /> : null}
      {criteria.data ? (
        <PlanCriteriaDialog
          record={criteria.data}
          open={editing}
          onOpenChange={setEditing}
          save={async (next, expectedRevision) => {
            const result = await library.planningSaveHomeCriteria(next, expectedRevision)
            if (result.ok || (result.failure.source === "library" && result.failure.error.code === "conflict"))
              await Promise.all(["planningHomeCriteria", "planningTargetRows", "planningProjectWindows"].map((c) => client.invalidateQueries({ queryKey: libraryKey(c as "planningHomeCriteria") })))
            return result
          }}
        />
      ) : null}
    </>
  )
}

interface SubjectRow {
  id: string
  name: string
  tonight: ObservingWindow_Serialize | null
  /** Why tonight has no window; null with one. */
  tonightWhy: string | null
  next: ObservingWindow_Serialize | null
  /** Why no later night has a window: "No windows" only when the subject never clears the altitude limit. */
  nextWhy: string
  gaps: string[]
  hasGoals: boolean
}

function SubjectsTable({ name, tonight, subjects, timeZone }: { name: string; tonight: string; subjects: SubjectPlanning_Serialize[]; timeZone: string }) {
  const m = useMessages()
  const rows = subjects.map((s) => rowOf(m, s, tonight))
  const range = (w: ObservingWindow_Serialize) => siteTimeRange(w.startUtc, w.endUtc, w.timeZone || timeZone)
  const columns: Column<SubjectRow>[] = [
    { id: "subject", header: m.project_col_subject(), cell: (r) => r.name, sortValue: (r) => r.name, rowHeader: true, truncate: true },
    {
      id: "tonight",
      header: m.project_tonight(),
      cell: (r) => (r.tonight ? (r.tonight.peakAltitudeDeg === null ? range(r.tonight) : m.home_window_peak({ range: range(r.tonight), altitude: String(Math.round(r.tonight.peakAltitudeDeg)) })) : (r.tonightWhy ?? m.project_none_tonight())),
      sortValue: (r) => r.tonight?.startUtc ?? null,
    },
    {
      id: "next",
      header: m.project_next_window(),
      cell: (r) => (r.next ? m.project_next_window_line({ night: formatNight(r.next.night), range: range(r.next) }) : r.nextWhy),
      sortValue: (r) => r.next?.startUtc ?? null,
    },
    {
      id: "gaps",
      header: m.project_goal_gaps(),
      cell: (r) => (r.gaps.length > 0 ? r.gaps.join(" · ") : r.hasGoals ? m.status_met() : m.projects_no_goals()),
      sortValue: (r) => r.gaps.length,
    },
  ]
  return <BoxTable label={m.project_planning_of({ name })} rows={rows} columns={columns} getRowId={(r) => r.id} empty={m.projects_no_subjects()} />
}

function rowOf(m: Messages, s: SubjectPlanning_Serialize, tonight: string): SubjectRow {
  const nights = s.windows?.nights ?? []
  const tonightNight = nights.find((n) => n.night === tonight)
  const best = tonightNight?.windows.reduce<ObservingWindow_Serialize | null>((a, w) => (a && !isBetter(w, a) ? a : w), null) ?? null
  const next = nights.filter((n) => n.night > tonight).flatMap((n) => n.windows)[0] ?? null
  const unavailable = s.windows?.unavailableReason
  const whole = s.windows === null ? m.project_reason_no_site() : unavailable ? NO_POSITION[unavailable](m) : null
  const tonightWhy = whole ?? (tonightNight?.noWindowReason ? NO_WINDOW[tonightNight.noWindowReason](m) : null)
  // Too low is the one reason that means no window at all; any other later night's reason is the short fact instead.
  const laterWhy = nights.filter((n) => n.night > tonight).find((n) => n.noWindowReason && n.noWindowReason !== "target_never_above")?.noWindowReason
  const nextWhy = whole ?? (laterWhy ? NO_WINDOW[laterWhy](m) : m.project_no_windows())
  const gaps = [...s.gaps.filter((g) => !g.met).map((g) => gapText(m, g)), ...s.panels.flatMap((p) => p.gaps.filter((g) => !g.met).map((g) => `${p.name}: ${gapText(m, g)}`))]
  const hasGoals = s.gaps.length > 0 || s.panels.some((p) => p.gaps.length > 0)
  return { id: s.subjectId, name: s.name ?? s.designation, tonight: best, tonightWhy, next, nextWhy, gaps, hasGoals }
}

/** The library's order for one night's windows (`tonight.rs` `better`): the longer, then the higher peak, then the earlier. */
function isBetter(w: ObservingWindow_Serialize, than: ObservingWindow_Serialize): boolean {
  if (w.durationMinutes !== than.durationMinutes) return w.durationMinutes > than.durationMinutes
  const peak = (x: ObservingWindow_Serialize) => x.peakAltitudeDeg ?? Number.NEGATIVE_INFINITY
  if (peak(w) !== peak(than)) return peak(w) > peak(than)
  return w.startUtc < than.startUtc
}

/** "Ha 10h to go": what one goal still needs, by the goal's own measure. */
function gapText(m: Messages, gap: GoalGap): string {
  const r = gap.remaining
  const amount = r.kind === "integration" ? (r.seconds === null ? m.status_unknown() : formatHours(r.seconds)) : m.target_goal_frames({ count: r.frames })
  const channel = "channel" in gap.goal ? gap.goal.channel : null
  return channel ? m.project_gap_channel_left({ channel, amount }) : m.project_gap_left({ amount })
}
