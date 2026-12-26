/**
 * S1 Home (PRJ-FR-17, PRJ-FR-22, root FR-020; D-W89): one dashboard of what
 * needs the user, what runs and when to capture next. A DetailPage with no
 * header buttons and no summary line. From 1280 px the sections stand in two
 * columns, Pending ingestions, Pending work and Open work on the left and
 * Status, Tonight and the calendar on the right, both columns ending on
 * one line; narrower, one column in that order. Each section shows at most 5 rows, then "All N ›" to the
 * owning page.
 *
 * Pending work, Open work (with each Project's Next action, PRJ-FR-18),
 * Status's background jobs and Tonight are `home_dashboard`'s, computed by
 * the library: Home never recomputes them. The library computes Tonight
 * and the calendar (`planning_calendar`, PLAN-FR-12) under Home's stored
 * criteria (criteria.ts); until the user sets them, both read
 * `criteria_unreadable`, and only Tonight offers to set them (home-planning.tsx).
 * Pending ingestions and Status's locations read the library directly.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { FolderPlus, Import } from "lucide-react"
import { type ReactNode, useState } from "react"
import {
  type ExpectedSession,
  type HomeDashboard_Serialize,
  type HomeProject,
  type LocationState,
  type OpenCalibrationProcess,
  library,
  type RunningWork,
  type SessionAction,
  type SessionSummary,
} from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ISSUES_QUERY, issueBadgeCounts } from "@/app/status-bar"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column, MenuItem, StepLink } from "@/components/app/contracts"
import { ActionError, EmptyState } from "@/components/app/feedback"
import { useFollowLink } from "@/components/app/links"
import { StatusBadge } from "@/components/app/status"
import { DetailPage, type DetailSection } from "@/components/templates/detail-page"
import { LocationFreeSpace } from "@/components/domain/location-space"
import { projectNextStep } from "@/components/domain/project-next-step"
import { formatCount } from "@/lib/format"
import { AddToProjectDialog } from "./add-to-project"
import { GoalsCell, ProjectCell, StageCell, waitsText } from "@/components/domain/open-work-cells"
import { STAGES, stageOf, summariseGoals, waitsOf } from "@/components/domain/open-work"
import { homeCriteriaQuery, SEED_CRITERIA } from "@/components/domain/plan-criteria"
import { PlanCriteriaDialog } from "@/components/domain/plan-criteria-dialog"
import { IngestionsTable, ROWS, useIngestions } from "./ingestions"
import { HomeCalendar, TonightGoals } from "./home-planning"
import { jobId, workTitle } from "@/components/domain/running-work"
import { useHomeArrangement } from "./home-order"
import { readFailureText } from "@/components/app/run-result"
import { byDeadline } from "./open-work-sort"
import { PENDING_KINDS, type PendingKind, pendingWithCalibration, pendingWork, type WorkRow } from "./pending-work"
import { allSessionsBrowseQuery, dashboardQuery, homeWrite, locationsQuery } from "./queries"
import { sessionLabel, useSessionObjects, useSessionSummaries } from "@/components/domain/session-label"
import type { Messages } from "@/lib/i18n"

type Follow = (link: StepLink) => void

const sessionLink = (sessionId: string, step?: string): StepLink => ({ to: "/sessions/$sessionId", params: { sessionId }, ...(step ? { search: { step } } : {}) })
const projectLink = (projectId: string): StepLink => ({ to: "/projects/$projectId", params: { projectId } })

/** "All 12 ›": the owning page, from a section that shows only its first rows. */
function allAction(m: Messages, follow: Follow, id: string, count: number, link: StepLink): Action[] {
  return count > ROWS ? [{ id: `${id}-all`, label: m.home_all({ count: formatCount(count) }), run: () => follow(link) }] : []
}

export function HomePage() {
  const m = useMessages()
  const follow = useFollowLink()
  const client = useQueryClient()
  const criteria = useQuery(homeCriteriaQuery())
  const [editing, setEditing] = useState(false)
  const dashboard = useQuery(dashboardQuery())
  const data = dashboard.data ?? null
  const ingestions = useIngestions()
  const locations = useQuery(locationsQuery())
  // An unreadable stored row opens the dialog on the seed over the row's own revision, which Tonight's placeholder criteria carry; no old values are needed.
  const record = data?.tonight.unavailableReason === "criteria_unreadable" ? { criteria: SEED_CRITERIA, revision: data.tonight.criteria.libraryRevision } : (criteria.data ?? null)
  const editCriteria = record ? () => setEditing(true) : undefined

  const dashboardBody = (body: (data: HomeDashboard_Serialize) => ReactNode) =>
    dashboard.error ? <ActionError message={readFailureText(m, dashboard.error)} onRetry={() => void dashboard.refetch()} /> : data ? body(data) : null
  const calibration = useQuery({ ...allSessionsBrowseQuery({ status: "needs_calibration" }), enabled: (data?.topLine.needsCalibration ?? 0) > 0 })
  const work = data ? pendingWork(data) : []
  // The one count the status bar and the source list read: the Sessions holding any issue, each once (F-35).
  const issues = useQuery(ISSUES_QUERY)
  const sessionsWithIssues = issues.data ? issueBadgeCounts(issues.data).sessions : undefined
  const pendingRows = pendingWithCalibration(work, calibration.data?.rows ?? [])
  const jobs = data ? data.runningWork.filter((w) => w.kind !== "import") : []
  const activeLocations = (locations.data ?? []).filter((s) => s.location.lifecycle === "active")
  const shownJobs = Math.min(jobs.length, activeLocations.length > 0 ? ROWS - 1 : ROWS)
  const shownLocations = Math.min(activeLocations.length, ROWS - shownJobs)
  const sections: DetailSection[] = [
    {
      id: "home-ingestions",
      title: m.home_ingestions(),
      count: ingestions.rows.length,
      flush: true,
      actions: allAction(m, follow, "home-ingestions", ingestions.rows.length, { to: "/settings/locations" }),
      content: <IngestionsTable ingestions={ingestions} />,
    },
    {
      id: "home-pending",
      title: m.home_pending_work(),
      count: sessionsWithIssues,
      flush: data !== null,
      actions: sessionsWithIssues !== undefined ? allAction(m, follow, "home-pending", sessionsWithIssues, { to: "/sessions", search: { issues: "with-issues", library: "1" } }) : [],
      content: dashboardBody((d) => <PendingTable dashboard={d} rows={pendingRows} calibration={calibration} follow={follow} />),
    },
    {
      id: "home-open",
      title: m.home_open_work(),
      count: data?.projects.length,
      flush: data !== null,
      actions: data ? allAction(m, follow, "home-open", data.projects.length, { to: "/projects" }) : [],
      content: dashboardBody((d) => (
        <>
          <OpenWorkTable projects={d.projects} follow={follow} />
          {d.calibrationProcesses.length > 0 ? <CalibrationProcessesTable processes={d.calibrationProcesses} follow={follow} /> : null}
        </>
      )),
    },
  ]
  const aside: DetailSection[] = [
    {
      id: "home-status",
      title: m.home_status(),
      flush: true,
      actions: [
        ...(activeLocations.length > shownLocations ? [{ id: "home-status-locations-all", label: m.home_all_locations({ count: formatCount(activeLocations.length) }), run: () => follow({ to: "/settings/locations" }) }] : []),
        ...(jobs.length > shownJobs ? [{ id: "home-status-jobs-all", label: m.home_all_jobs({ count: formatCount(jobs.length) }), run: () => follow({ to: "/activity", search: { running: "1" } }) }] : []),
      ],
      content: (
        <>
          <LocationsTable locations={activeLocations} limit={shownLocations} loading={locations.isPending} error={locations.error ? { message: readFailureText(m, locations.error), onRetry: () => void locations.refetch() } : undefined} follow={follow} />
          {data ? <JobsTable jobs={jobs} limit={shownJobs} follow={follow} /> : null}
        </>
      ),
    },
    {
      id: "home-tonight",
      title: data?.tonight.site ? m.home_tonight_at({ site: data.tonight.site.name }) : m.home_tonight(),
      count: data && !data.tonight.unavailableReason ? data.tonight.goals.length : undefined,
      flush: data !== null,
      actions: [
        ...(editCriteria && data ? [{ id: "home-edit-criteria", label: m.home_edit_criteria(), run: editCriteria }] : []),
        ...(data ? allAction(m, follow, "home-tonight", data.tonight.goals.length, { to: "/targets" }) : []),
      ],
      content: dashboardBody((d) => <TonightGoals tonight={d.tonight} projects={d.projects} follow={follow} onSetCriteria={editCriteria} />),
    },
    {
      id: "home-calendar",
      title: m.home_calendar(),
      content: dashboardBody((d) => <HomeCalendar tonight={d.tonight.night} reason={d.tonight.unavailableReason} />),
    },
  ]
  const arranged = useHomeArrangement([...sections, ...aside])
  return (
    <>
      <DetailPage title={m.nav_home()} sections={arranged.sections} aside={arranged.aside} alignColumns />
      {record ? (
        <PlanCriteriaDialog
          record={record}
          open={editing}
          onOpenChange={setEditing}
          save={(next, expectedRevision) => homeWrite(client, () => library.planningSaveLibraryCriteria(next, expectedRevision))}
        />
      ) : null}
    </>
  )
}

// Pending work -----------------------------------------------------------------

function pendingGroup(m: Messages, kind: PendingKind): string {
  const group: Record<PendingKind, () => string> = {
    "needs-target": m.sessions_filter_needs_target,
    unreviewed: m.status_needs_review,
    "needs-calibration": m.sessions_filter_needs_calibration,
    "not-in-project": m.sessions_filter_not_in_project,
    "ready-to-add": m.home_group_ready,
  }
  return group[kind]()
}

const workKey = (w: WorkRow) => `${w.kind}:${w.sessionId}${w.kind === "ready-to-add" || w.kind === "unreviewed" ? `:${w.item.projectId}` : ""}`
const expectedOf = (summary: SessionSummary): ExpectedSession => ({ sessionId: summary.session.id, groupingRevision: summary.session.groupingRevision, decisionRevision: summary.session.decisionRevision })

function PendingTable({ dashboard, rows: all, calibration, follow }: { dashboard: HomeDashboard_Serialize; rows: WorkRow[]; calibration: { isPending: boolean; error: unknown; refetch: () => unknown }; follow: Follow }) {
  const m = useMessages()
  const client = useQueryClient()
  const [adding, setAdding] = useState<{ session: ExpectedSession; name: string } | null>(null)
  const shown = all.slice(0, ROWS)
  // Unreviewed and ready rows name only their session: read each shown one for its label.
  const summaries = new Map(useSessionSummaries(shown.filter((w) => w.kind === "unreviewed" || w.kind === "ready-to-add").map((w) => w.sessionId)))
  for (const w of shown) if ("summary" in w) summaries.set(w.sessionId, w.summary)
  // Needs a Target rows name the OBJECT header, a hint only (PRJ-FR-19, D-W129).
  const objects = useSessionObjects(shown.filter((w) => w.kind === "needs-target").map((w) => w.sessionId))
  const projectName = (id: string) => dashboard.projects.find((p) => p.project.id === id)?.project.name ?? "–"
  const name = (w: WorkRow) => {
    const summary = summaries.get(w.sessionId)
    return summary ? sessionLabel(m, summary.session) : "–"
  }
  const counts: Record<PendingKind, number> = {
    "needs-target": dashboard.topLine.needsTarget,
    unreviewed: dashboard.newSessions.unreviewed.length,
    "needs-calibration": dashboard.topLine.needsCalibration,
    "not-in-project": dashboard.topLine.notInAnyProject,
    "ready-to-add": dashboard.newSessions.readyToAdd.length,
  }
  const needsText = (w: WorkRow): string => {
    switch (w.kind) {
      case "unreviewed":
        return m.session_frames_unreviewed({ count: w.item.frames, frames: formatCount(w.item.frames) })
      case "ready-to-add":
        return m.home_ready_for({ name: projectName(w.item.projectId) })
      case "needs-target": {
        const object = objects.get(w.sessionId)
        if (object === undefined) return pendingGroup(m, w.kind)
        return m.home_needs_object({ group: pendingGroup(m, w.kind), object: object === null ? m.session_no_object() : m.session_object_is({ object }) })
      }
      default:
        return pendingGroup(m, w.kind)
    }
  }
  const actionFor = (w: WorkRow, a: SessionAction): Action | null => {
    switch (a.kind) {
      case "choose_target":
        return { id: "choose-target", label: m.session_choose_target(), run: () => follow(sessionLink(w.sessionId, "target")) }
      case "review_frames":
        return { id: "review", label: m.session_review_frames(), run: () => follow(sessionLink(w.sessionId, "review")) }
      case "open_suggestions":
        return { id: "open-suggestions", label: m.target_open_project(), run: () => follow(projectLink(a.projectId)) }
      case "create_project": {
        const summary = summaries.get(w.sessionId)
        if (!summary) return null
        return {
          id: "create-project",
          label: m.newproject_create(),
          run: async () => {
            const input = await library.projectPrefillFromSession(w.sessionId)
            if (!input.ok) return input
            // The prefill's one subject is the Target it resolved; the write refuses if that changed.
            const targetId = input.data.subjects[0]?.targetId ?? ""
            const created = await homeWrite(client, () => library.projectCreateFromSession(expectedOf(summary), input.data, targetId))
            if (created.ok) follow(projectLink(created.data.id))
            return created
          },
        }
      }
      case "add_to_project": {
        const summary = summaries.get(w.sessionId)
        if (!summary) return null
        return { id: "add-to-project", label: m.session_add_to_project(), opensDialog: true, run: () => setAdding({ session: expectedOf(summary), name: sessionLabel(m, summary.session) }) }
      }
    }
  }
  const actions = (w: WorkRow): Action[] => {
    if (w.kind === "needs-calibration") return [{ id: "choose-calibration", label: m.home_choose_calibration(), run: () => follow(sessionLink(w.sessionId)) }]
    return w.actions.flatMap((a) => actionFor(w, a) ?? [])
  }
  const columns: Column<WorkRow>[] = [
    { id: "item", header: m.session_label(), rowHeader: true, truncate: true, sortValue: name, cell: name },
    { id: "needs", header: m.home_column_needs(), sortValue: needsText, cell: needsText },
  ]
  // A known calibration count with an unread list is not a first run: say so, never "import to start".
  const calibrationUnread = dashboard.topLine.needsCalibration > 0 && all.every((w) => w.kind !== "needs-calibration")
  const firstRun = dashboard.topLine.needsTarget + dashboard.topLine.notInAnyProject + dashboard.topLine.needsCalibration === 0 && all.length === 0
  const unreadEmpty = calibrationUnread && all.length === 0
  const calibrationError = calibration.error ? { message: readFailureText(m, calibration.error), onRetry: () => void calibration.refetch() } : undefined
  return (
    <>
      <BoxTable
        label={m.home_pending_work()}
        rows={shown}
        columns={columns}
        getRowId={workKey}
        rowLabel={name}
        groups={shown.length > 0 ? { key: (w) => w.kind, label: (kind) => m.home_pending_group({ group: pendingGroup(m, kind as PendingKind), count: formatCount(counts[kind as PendingKind]) }), compare: (a, b) => PENDING_KINDS.indexOf(a as PendingKind) - PENDING_KINDS.indexOf(b as PendingKind) } : undefined}
        primaryRowAction={(w) => actions(w)[0] ?? null}
        rowActions={(w): MenuItem[] => [...actions(w).slice(1), { id: "open", label: m.project_open_session(), run: () => follow(sessionLink(w.sessionId)) }]}
        onRowClick={(w) => follow(sessionLink(w.sessionId))}
        loading={unreadEmpty && calibration.isPending}
        error={unreadEmpty && calibrationError ? calibrationError : undefined}
        empty={firstRun ? <EmptyState icon={Import} title={m.home_import_to_start()} action={<ActionButton action={{ id: "import", label: m.import_open(), opensDialog: true, run: () => follow({ to: "/import" }) }} />} /> : m.home_nothing_to_sort()}
      />
      {/* Readable rows from the other lists stay; this list's own failure shows beside them. */}
      {calibrationError && calibrationUnread && !unreadEmpty ? <ActionError message={calibrationError.message} onRetry={calibrationError.onRetry} /> : null}
      {adding ? <AddToProjectDialog session={adding.session} target={null} sessionName={adding.name} open onOpenChange={(open) => !open && setAdding(null)} /> : null}
    </>
  )
}

// Open work --------------------------------------------------------------------

function OpenWorkTable({ projects, follow }: { projects: HomeProject[]; follow: Follow }) {
  const m = useMessages()
  const stageOrder = (p: HomeProject) => STAGES.indexOf(stageOf(p.goals.length, p.next))
  const next = (p: HomeProject) => projectNextStep(m, p.project.id, p.next)
  const columns: Column<HomeProject>[] = [
    { id: "name", header: m.home_column_project(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (p) => p.project.name, cell: (p) => <ProjectCell project={p} /> },
    { id: "stage", header: m.home_column_stage(), sortValue: stageOrder, cell: (p) => <StageCell project={p} /> },
    { id: "goals", header: m.home_column_goals(), sortValue: (p) => { const l = summariseGoals(p.goals).least; return l && l.target > 0 ? l.inProject / l.target : null }, cell: (p) => <GoalsCell project={p} /> },
    { id: "waits", header: m.home_column_waits(), sortValue: (p) => waitsText(m, waitsOf(p.next)), cell: (p) => waitsText(m, waitsOf(p.next)) },
    { id: "deadline", header: m.targets_deadline(), sortValue: (p) => p.nightsLeft, cell: (p) => deadlineText(m, p) },
    { id: "pending-changes", header: m.project_pending_changes(), align: "right", sortValue: (p) => p.pendingChanges, cell: (p) => formatCount(p.pendingChanges) },
    { id: "next", header: m.home_column_next(), sortValue: (p) => next(p).label, cell: (p) => <ActionButton size="xs" action={{ id: `next-${p.project.id}`, label: next(p).label, run: () => follow(next(p).link) }} /> },
  ]
  return (
    <>
      <BoxTable
        label={m.home_open_work()}
        rows={byDeadline(projects).slice(0, ROWS)}
        columns={columns}
        getRowId={(p) => p.project.id}
        rowLabel={(p) => p.project.name}
        rowActions={(p) => {
          const next = projectNextStep(m, p.project.id, p.next)
          return [
            { id: "next", label: next.label, run: () => follow(next.link) },
            { id: "open", label: m.target_open_project(), run: () => follow(projectLink(p.project.id)) },
          ]
        }}
        onRowClick={(p) => follow(projectLink(p.project.id))}
        empty={<EmptyState icon={FolderPlus} title={m.home_no_projects_in_progress()} action={<ActionButton action={{ id: "new-project", label: m.newproject_open_ellipsis(), opensDialog: true, run: () => follow({ to: "/projects", search: { new: "open" } }) }} />} />}
      />
    </>
  )
}

function deadlineText(m: Messages, p: HomeProject): string {
  const d = p.deadline
  if (!d) return m.domain_window_none()
  if (d.state === "open") return m.domain_window_nights_left({ count: d.nightsLeft, n: formatCount(d.nightsLeft) })
  if (d.state === "upcoming") return m.domain_window_opens_in({ count: d.opensIn, n: formatCount(d.opensIn) })
  return d.deadline.kind === "season" ? m.domain_window_season_over() : m.domain_window_finish_by_passed()
}

function CalibrationProcessesTable({ processes, follow }: { processes: OpenCalibrationProcess[]; follow: Follow }) {
  const m = useMessages()
  const kind = { bias: m.calibration_kind_bias, dark: m.calibration_kind_dark, flat: m.calibration_kind_flat }
  const step = { stack: m.calibration_step_stack, detect: m.calibration_step_detect, import: m.calibration_step_import, register: m.calibration_step_register, raws: m.calibration_step_raws }
  const nextLabel = (p: OpenCalibrationProcess) => (p.current ? step[p.current]() : "")
  const columns: Column<OpenCalibrationProcess>[] = [
    { id: "process", header: m.calibration_process(), rowHeader: true, truncate: true, sortValue: (p) => kind[p.kind](), cell: (p) => kind[p.kind]() },
    { id: "steps", header: m.calibration_steps(), align: "right", sortValue: (p) => p.stepsDone, cell: (p) => `${formatCount(p.stepsDone)}/${formatCount(p.stepsTotal)}` },
    {
      id: "next",
      header: m.home_column_next(),
      sortValue: nextLabel,
      cell: (p) => (p.current ? <ActionButton size="xs" action={{ id: `process-${p.processId}`, label: nextLabel(p), run: () => follow(sessionLink(p.sessionId)) }} /> : null),
    },
  ]
  return (
    <BoxTable
      label={m.calibration_processes_caption()}
      rows={processes.slice(0, ROWS)}
      columns={columns}
      getRowId={(p) => p.processId}
      rowLabel={(p) => kind[p.kind]()}
      onRowClick={(p) => follow(sessionLink(p.sessionId))}
      empty={null}
    />
  )
}

// Status -----------------------------------------------------------------------

function LocationsTable({ locations: active, limit, loading, error, follow }: { locations: LocationState[]; limit: number; loading: boolean; error?: { message: string; onRetry: () => void }; follow: Follow }) {
  const m = useMessages()
  const link = (id: string): StepLink => ({ to: "/settings/locations", search: { locationId: id } })
  const columns: Column<LocationState>[] = [
    { id: "location", header: m.home_column_location(), rowHeader: true, truncate: true, sortValue: (r) => r.location.name, cell: (r) => r.location.name },
    {
      id: "status",
      header: m.home_column_status(),
      sortValue: (r) => r.location.availability,
      cell: (r) => {
        const a = r.location.availability
        return <StatusBadge kind="availability" value={a === "available" ? "online" : a === "unreadable" || a === "identity_conflict" ? "unreadable" : a === "missing" ? "absent" : "offline"} />
      },
    },
    {
      id: "free",
      header: m.run_check_space(),
      align: "right",
      sortValue: (r) => r.location.freeBytes,
      // Unknown while offline or unprobeable, never zero; the Status column says why.
      cell: (r) => <LocationFreeSpace location={r.location} />,
    },
  ]
  return (
    <BoxTable
      label={m.home_locations()}
      rows={active.slice(0, limit)}
      columns={columns}
      getRowId={(r) => r.location.id}
      rowLabel={(r) => r.location.name}
      rowActions={(r) => [{ id: "open", label: m.verb_open(), run: () => follow(link(r.location.id)) }]}
      onRowClick={(r) => follow(link(r.location.id))}
      loading={loading}
      error={error}
      empty={m.storage_no_locations()}
    />
  )
}

function workLink(w: RunningWork): StepLink {
  switch (w.kind) {
    case "project":
      return projectLink(w.operation.projectId)
    case "import":
      return { to: "/import", search: { step: "run", import: w.importId } }
    default:
      return { to: "/activity", search: { running: "1" } }
  }
}

/** Background jobs other than imports, which show in Pending ingestions (PRJ-FR-17 section 4). */
function JobsTable({ jobs, limit, follow }: { jobs: RunningWork[]; limit: number; follow: Follow }) {
  const m = useMessages()
  const columns: Column<RunningWork>[] = [
    { id: "job", header: m.home_column_job(), rowHeader: true, truncate: true, sortValue: (w) => workTitle(m, w), cell: (w) => workTitle(m, w) },
    { id: "status", header: m.home_column_status(), static: true, cell: () => <StatusBadge kind="operation" value="running" /> },
  ]
  return (
    <BoxTable
      label={m.home_jobs()}
      rows={jobs.slice(0, limit)}
      columns={columns}
      getRowId={jobId}
      rowLabel={(w) => workTitle(m, w)}
      rowActions={(w) => [{ id: "open", label: m.verb_open(), run: () => follow(workLink(w)) }]}
      onRowClick={(w) => follow(workLink(w))}
      empty={m.home_nothing_running()}
    />
  )
}
