/**
 * The Project page's Planning box (065 PRJ-FR-07, J20 S7): planning for the
 * Project's own subjects, above its steps, on the Sessions tab.
 *
 * - The header line: the planning site (the default until the user picks
 *   another, kept in `?site=`), tonight's darkness window and the Moon.
 * - One row per subject: its best window tonight, its next window after
 *   tonight, and what its goals still need, in the subject's order. Panel
 *   goals of a mosaic follow under their panel's name.
 * - Open in Planner opens Targets on this Project, its rigs and the site.
 *
 * The library computes every value (`planning.ts`); the box only words them.
 * Without a site or Home's criteria it names the gap and the way to close
 * it; a failed read shows the library's reason with Retry.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { MapPin, SlidersHorizontal, Telescope } from "lucide-react"
import { useState } from "react"
import { failureOf, type GoalGap, library, type NoWindowReason, type ObservingWindow_Serialize, type PlanningUnknownReason, type SubjectPlanning_Serialize } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { ActionError, EmptyState, TableSkeleton, UnknownValue } from "@/components/app/feedback"
import { SitePicker } from "@/components/app/pickers"
import { failureMessage } from "@/components/app/run-result"
import { homeCriteriaQuery } from "@/components/domain/plan-criteria"
import { PlanCriteriaDialog } from "@/components/domain/plan-criteria-dialog"
import { DarkLine, MoonLine, moonOf, siteTimeRange } from "@/components/domain/sky-lines"
import type { DetailSection } from "@/components/templates/detail-page"
import { formatHours, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { type ProjectPlanningState, useProjectPlanning } from "./planning"
import type { ProjectHeader } from "./queries"

type Search = Record<string, string | undefined>

const NO_WINDOW: Record<NoWindowReason, (m: Messages) => string> = {
  never_dark: (m) => m.targets_no_window_never_dark(),
  target_never_above: (m) => m.targets_no_window_too_low(),
  moon_excluded: (m) => m.targets_no_window_moon(),
  shorter_than_minimum: (m) => m.targets_no_window_short(),
  no_overlap: (m) => m.targets_no_window_no_overlap(),
}

const NO_POSITION = {
  target_coordinates_unknown: (m: Messages) => m.tonight_no_coordinates(),
  unsupported_coordinate_frame: (m: Messages) => m.targets_reason_unsupported_frame(),
}

/** The Planning box as a Sessions tab section; the site is `?site=`, the default site while it is absent. */
export function usePlanningSection(header: ProjectHeader, search: Search): DetailSection {
  const m = useMessages()
  const navigate = useNavigate()
  const picked = search.site ?? null
  const state = useProjectPlanning(header.id, picked)
  const siteId = state.state === "ready" ? state.basis.site.id : picked
  const pickSite = (site: string | null) => void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: { ...search, site: site ?? undefined }, replace: true })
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
    content: <PlanningBox header={header} state={state} siteId={siteId} onSite={pickSite} />,
  }
}

function PlanningBox({ header, state, siteId, onSite }: { header: ProjectHeader; state: ProjectPlanningState; siteId: string | null; onSite: (site: string | null) => void }) {
  const m = useMessages()
  const sites = useQuery(libraryQuery("planningListSites"))
  const navigate = useNavigate()
  const picker = sites.data ? (
    <SitePicker
      value={siteId ?? sites.data.defaultSiteId}
      sites={sites.data.sites}
      defaultSiteId={sites.data.defaultSiteId}
      onChange={(site) => onSite(site === sites.data.defaultSiteId ? null : site)}
      onManage={() => void navigate({ to: "/settings/sites" })}
    />
  ) : null
  switch (state.state) {
    case "loading":
      return <TableSkeleton rows={2} columns={4} label={m.common_loading()} />
    case "failed": {
      const failure = failureOf(state.error)
      return (
        <>
          {picker}
          <ActionError message={failure ? failureMessage(m, failure) : m.action_failure_unreachable()} onRetry={state.retry} />
        </>
      )
    }
    case "unavailable":
      return (
        <>
          {state.reason === "no_site" ? null : picker}
          <Unavailable reason={state.reason} onAddSite={() => void navigate({ to: "/settings/sites" })} />
        </>
      )
    case "ready": {
      const { basis, moon, darkness, planning } = state
      const timeZone = planning.timeZone ?? basis.timeZone
      return (
        <>
          <KeyValueList
            columns={2}
            items={[
              { label: m.plan_site(), value: picker ?? planning.site?.name ?? basis.site.name },
              { label: m.plan_dark(), value: <DarkLine darkness={darkness ? { start: darkness.startUtc, end: darkness.endUtc } : null} timeZone={timeZone} /> },
              ...(moon ? [{ label: m.tonight_moon(), value: <MoonLine moon={moonOf(moon)} timeZone={timeZone} /> }] : []),
            ]}
          />
          <SubjectsTable name={header.name} tonight={basis.night} subjects={planning.subjects} timeZone={timeZone} />
        </>
      )
    }
  }
}

/** What the library could not plan without: a site, then Home's criteria, each with the way to set it. */
function Unavailable({ reason, onAddSite }: { reason: PlanningUnknownReason; onAddSite: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const criteria = useQuery(homeCriteriaQuery())
  const [editing, setEditing] = useState(false)
  if (reason !== "no_criteria") return <EmptyState icon={MapPin} title={m.home_no_site_yet()} action={<ActionButton action={{ id: "planning-add-site", label: m.tonight_add_site(), run: onAddSite }} />} />
  return (
    <>
      <EmptyState icon={SlidersHorizontal} title={m.home_no_criteria_yet()} action={<ActionButton action={{ id: "planning-set-criteria", label: m.home_set_criteria(), opensDialog: true, run: () => setEditing(true) }} />} />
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
      cell: (r) => (r.tonight ? (r.tonight.peakAltitudeDeg === null ? range(r.tonight) : m.home_window_peak({ range: range(r.tonight), altitude: String(Math.round(r.tonight.peakAltitudeDeg)) })) : <UnknownValue label={r.tonightWhy ?? m.project_none_tonight()} />),
      sortValue: (r) => r.tonight?.startUtc ?? null,
    },
    {
      id: "next",
      header: m.project_next_window(),
      cell: (r) => (r.next ? m.project_next_window_line({ night: formatNight(r.next.night), range: range(r.next) }) : m.project_no_windows()),
      sortValue: (r) => r.next?.startUtc ?? null,
    },
    {
      id: "gaps",
      header: m.project_goal_gaps(),
      cell: (r) => (r.gaps.length > 0 ? r.gaps.join(" · ") : r.hasGoals ? m.status_met() : m.projects_no_goals()),
      sortValue: (r) => r.gaps.length,
    },
  ]
  return <BoxTable label={m.project_planning_of({ name })} rows={rows} columns={columns} getRowId={(r) => r.id} empty={m.project_no_windows()} />
}

function rowOf(m: Messages, s: SubjectPlanning_Serialize, tonight: string): SubjectRow {
  const nights = s.windows?.nights ?? []
  const tonightNight = nights.find((n) => n.night === tonight)
  const best = tonightNight?.windows.reduce<ObservingWindow_Serialize | null>((a, w) => (a && a.durationMinutes >= w.durationMinutes ? a : w), null) ?? null
  const next = nights.filter((n) => n.night > tonight).flatMap((n) => n.windows)[0] ?? null
  const unavailable = s.windows?.unavailableReason
  const tonightWhy = unavailable ? NO_POSITION[unavailable](m) : tonightNight?.noWindowReason ? NO_WINDOW[tonightNight.noWindowReason](m) : null
  const gaps = [...s.gaps.filter((g) => !g.met).map((g) => gapText(m, g)), ...s.panels.flatMap((p) => p.gaps.filter((g) => !g.met).map((g) => `${p.name}: ${gapText(m, g)}`))]
  const hasGoals = s.gaps.length > 0 || s.panels.some((p) => p.gaps.length > 0)
  return { id: s.subjectId, name: s.name ?? s.designation, tonight: best, tonightWhy, next, gaps, hasGoals }
}

/** "Ha 10h to go": what one goal still needs, by the goal's own measure. */
function gapText(m: Messages, gap: GoalGap): string {
  const r = gap.remaining
  const amount = r.kind === "integration" ? (r.seconds === null ? m.status_unknown() : formatHours(r.seconds)) : m.target_goal_frames({ count: r.frames })
  const channel = "channel" in gap.goal ? gap.goal.channel : null
  return channel ? m.project_gap_channel_left({ channel, amount }) : m.project_gap_left({ amount })
}
