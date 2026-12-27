/**
 * A Target (`/targets/$targetId`, PLAN-FR-02, PLAN-TGT-FR-17): its Plan
 * area on a DetailPage, every planning value as the library computed it.
 *
 * - Header: the path back to Targets (keeping its view, night and site),
 *   the Favourite toggle beside the title, Add to Project… (one of
 *   the Target's sessions into an open Project, unavailable with none open)
 *   and New Project…, which opens New Project with this Target as its subject.
 *   The Target menu holds Export calendar…: a header takes three standard
 *   actions (DetailPage).
 * - Tonight: the page's night at its planning site and zone, with the
 *   Target's Max alt, Img time, each band graded under its Moon curve, the
 *   darkness window, the Moon and the grade of each of its unfinished
 *   goals tonight.
 * - Windows: each night of the coming week with its windows
 *   (`planning_compute_windows`), or why it has none.
 * - Goals: each open Project's goal gaps for this Target, per subject and
 *   mosaic panel (`planning_target_gaps`).
 * - Notifications: the reviewed opt-in and the subscription's state
 *   (planned-tools.tsx).
 * - Identity and Library: the catalogue record, and captured, usable and
 *   Unreviewed integration per channel (`library_target_coverage`,
 *   LIB-FR-08) with the session count.
 * - Projects: the open Projects that have the Target as a subject, or
 *   "No Project".
 *
 * The page reads its Target with `targets_get` under its list's planning
 * context (the URL's site, night and rig), so it shows what the list row
 * shows, in My targets or not. Without a site or Home's criteria the planning
 * values read unknown with that reason; an unsaved Target reads as missing.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { Link, useNavigate, useParams, useSearch } from "@tanstack/react-router"
import { CalendarArrowDown, Crosshair, FolderInput, FolderPlus, Star } from "lucide-react"
import { Fragment, useState } from "react"
import {
  failureOf,
  type AngularSize,
  type DarknessWindow_Serialize,
  type EffectivePlanCriteria,
  type GoalGap,
  type PlanMoonAvoidance,
  type NightMoon_Serialize,
  type NightPlan_Serialize,
  type NoWindowReason,
  type ProjectGaps,
  type RigSelection,
  type SessionSummary,
  type SkyCoordinates,
  type TargetRow_Serialize,
  type TargetsQuery_Deserialize,
  type TargetsBasis_Serialize,
  type WindowSet_Serialize,
} from "@/api/ipc"
import { useAddPrerequisite } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { ActionButton, useAction } from "@/components/app/actions"
import { ActionToggle } from "@/components/app/action-toggle"
import { BoxTable } from "@/components/app/box"
import type { Action, Column } from "@/components/app/contracts"
import { KeyValueList, type KeyValueItem } from "@/components/app/data"
import { ActionError, DetailSkeleton, EmptyState, TableSkeleton, UnknownValue } from "@/components/app/feedback"
import { usePlanningSite } from "@/components/domain/planning-site"
import { MOON_LIMITS } from "@/components/domain/moon-penalty"
import { DarkLine, MoonLine, MoonPenaltyLegend, MoonPenaltyNight } from "@/components/domain/sky-lines"
import { type GradeBadge, GradeBadges } from "@/components/domain/grade-badges"
import type { PathItem } from "@/components/app/page"
import { type DetailSection, DetailPage } from "@/components/templates/detail-page"
import { libraryQuery } from "@/api/query"
import { keyParts, useSessionSummaries } from "@/components/domain/session-label"
import { DuplicatesBadge } from "@/components/domain/duplicates-badge"
import { formatCount, formatDateTime, formatDec, formatDegrees, formatHours, formatList, formatListParts, formatNight, formatRa, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { WhyGuidance } from "@/components/domain/why-guidance"
import { openProjects, openProjectsQuery } from "@/components/domain/add-to-project-dialog"
import { AddToProjectDialog } from "./add-to-project"
import { channelCoverageText, coverageByChannel, coverageCopies } from "./coverage"
import { goalGradesFor } from "./good-tonight"
import { readFailureText } from "@/components/app/run-result"
import { favouriteAction, planAction as planActionFor, RecommendationBadge, Unknown, windowText } from "./parts"
import { ExportCalendarDialog, NotificationsPanel, RemindersDialog } from "./planned-tools"
import { equipmentQuery, gapsQuery, libraryQueryWhen, PLAN_NIGHTS, useGuidanceCurves } from "./queries"
import { darknessTonight, moonTonight } from "./sky-tonight"
import { bandGrades, capturedText, fitText, imgTimeText, parseRigs, type SearchParams, targetContext } from "./targets-model"

export function TargetPage() {
  const m = useMessages()
  const navigate = useNavigate()
  const { targetId } = useParams({ strict: false }) as { targetId: string }
  const search = useSearch({ strict: false }) as SearchParams
  const shared = usePlanningSite()
  // The URL's site wins; without one the list's shared planning site applies (J20 S7).
  const read = useQuery(libraryQueryWhen("targetsGet", [targetId, { ...targetContext(search), siteId: search.site ?? shared }]))
  const detail = read.data
  const path = [{ label: m.nav_targets(), link: { to: "/targets", search: search as Record<string, string> } }]
  const failure = failureOf(read.error)
  const missing = failure?.source === "library" && failure.error.code === "not_found" && failure.error.identity === targetId
  const failed = read.error && !missing ? { error: read.error, retry: read.refetch } : null

  if (failed) {
    return (
      <DetailPage
        path={path}
        title={m.nav_targets()}
        sections={[{ id: "failed", title: m.target_tonight(), content: <ActionError message={readFailureText(m, failed.error)} onRetry={() => void failed.retry()} /> }]}
      />
    )
  }

  if (missing) {
    return (
      <DetailPage
        path={path}
        title={m.nav_targets()}
        sections={[{ id: "missing", title: m.targets_not_in_library(), content: <EmptyState icon={Crosshair} title={m.targets_not_in_library()} action={<ActionButton action={{ id: "back", label: m.nav_targets(), run: () => void navigate({ to: "/targets", search }) }} />} /> }]}
      />
    )
  }
  if (!detail) return <DetailSkeleton label={m.common_loading()} />
  return <TargetBody row={detail.row} criteria={detail.criteria} basis={detail.basis} moon={detail.moon} darkness={detail.darkness} rigs={parseRigs(search)} context={targetContext(search)} path={path} />
}

function TargetBody({
  row,
  criteria,
  basis,
  moon,
  darkness,
  rigs,
  context,
  path,
}: {
  row: TargetRow_Serialize
  /** The criteria the page planned under; the Plan area windows and reminders take them. */
  criteria: EffectivePlanCriteria
  basis: TargetsBasis_Serialize | null
  moon: NightMoon_Serialize | null
  darkness: DarknessWindow_Serialize | null
  /** The page's rig selection: the Plan area windows take its bands' curves, as Img time does (PLAN-FR-02). */
  rigs: RigSelection
  /** The list's planning context: Fit is read under it for each saved rig. */
  context: TargetsQuery_Deserialize
  path: PathItem[]
}) {
  const m = useMessages()
  const navigate = useNavigate()
  const AddSite = useAddPrerequisite("site")
  const client = useQueryClient()
  const runner = useAction()
  const target = row.target
  const [dialog, setDialog] = useState<"reminders" | "export" | "project" | null>(null)
  const windowQuery = basis ? { targetId: target.id, siteId: basis.site.id, firstNight: basis.night, nights: PLAN_NIGHTS, criteria: criteria.values, projectId: criteria.projectId, moonCurves: rigs } : null
  const windows = useQuery(libraryQueryWhen("planningComputeWindows", windowQuery ? [windowQuery] : null))
  const gaps = useQuery(gapsQuery(target.id))
  // One read per saved rig: the Target's Fit on every rig, whichever rig the list selected (PLAN-TGT-FR-11).
  const savedRigs = useQuery(equipmentQuery()).data ?? []
  const rigReads = useQueries({ queries: savedRigs.map((rig) => libraryQueryWhen("targetsGet", [target.id, { ...context, rigs: { kind: "rig", equipmentId: rig.id } }])) })
  const fits: RigFitRead[] = savedRigs.map((rig, i) => ({ rig, read: rigReads[i]! }))
  const tonight = useQuery(libraryQueryWhen("planningTonight", basis ? [{ night: basis.night }] : null))
  const coverage = useQuery(libraryQueryWhen("libraryTargetCoverage", [target.id]))
  const projects = useQuery(openProjectsQuery())
  const open = openProjects(projects.data)
  const channels = coverageByChannel(coverage.data)
  const sessionRows = sessionRowsOf(coverage.data)
  const summaries = useSessionSummaries(sessionRows.map((r) => r.sessionId))

  const keys = windows.data?.nights.flatMap((n) => n.windows.map((w) => w.key)) ?? []
  const exportAction: Action = {
    id: "export-calendar",
    label: m.plan_export_calendar(),
    icon: CalendarArrowDown,
    opensDialog: true,
    run: () => setDialog("export"),
    unavailable: keys.length === 0 ? { action: m.actions_blocked({ action: m.plan_export_calendar() }), reason: m.plan_nothing_upcoming(), blockers: [] } : undefined,
  }
  const plan = useQuery(libraryQueryWhen("planningPlan", []))
  const planAction = planActionFor(m, client, target.id, plan)
  const guidanceCurves = useGuidanceCurves(context.projectId)
  // New Project… (J20 S1/S2): Projects opens New Project with this Target as its subject.
  const newProjectAction: Action = {
    id: "new-project",
    label: m.newproject_title(),
    icon: FolderPlus,
    opensDialog: true,
    run: () => void navigate({ to: "/projects", search: { new: "open", target: target.id, targetName: target.designation } }),
  }
  // Add to Project… (J20 S1): unavailable until an open Project exists.
  const addToProjectAction: Action = {
    id: "add-to-project",
    label: m.session_add_to_project(),
    icon: FolderInput,
    opensDialog: true,
    run: () => setDialog("project"),
    unavailable: open.length === 0 ? { action: m.actions_blocked({ action: m.session_add_to_project() }), reason: projects.error ? readFailureText(m, projects.error) : projects.isSuccess ? m.target_no_open_project() : m.home_reading(), blockers: [] } : undefined,
  }
  const fav = favouriteAction(m, client, target.id, row.favourite, target.designation)
  // Grades come from Home's Tonight, which is at the default site: shown only when the page plans there too.
  const grades = tonight.data && basis && tonight.data.site?.id === basis.site.id ? goalGradesFor(tonight.data, target.id) : null

  const sections: DetailSection[] = [
    { id: "tonight", title: m.target_tonight(), content: <KeyValueList items={tonightItems(m, row, basis, moon, darkness, grades, fits, guidanceCurves)} /> },
    { id: "windows", title: m.tonight_window(), content: windowsContent(m, basis, windows) },
    goalsSection(m, newProjectAction, gaps),
    { id: "notifications", title: m.plan_reminders(), content: <NotificationsPanel targetId={target.id} onEnable={() => setDialog("reminders")} /> },
  ]
  const aside: DetailSection[] = [
    { id: "identity", title: m.target_identity(), content: <KeyValueList items={identityItems(m, row)} /> },
    {
      id: "library",
      title: m.nav_library(),
      content: (
        <>
          <KeyValueList
            items={[
              { label: m.nav_sessions(), value: row.sessions > 0 ? formatCount(row.sessions) : m.target_no_sessions() },
              { label: m.coverage_captured(), value: capturedText(m, row.captured) ?? m.target_library_empty() },
              ...channels.map((c) => ({ label: c.channel ?? m.palette_session_no_filter(), value: channelCoverageText(m, c) })),
            ]}
          />
          {sessionRows.length > 0 ? <SessionRowsTable m={m} rows={sessionRows} summaries={summaries} /> : null}
          {coverage.error ? (
            <ActionError message={readFailureText(m, coverage.error)} onRetry={() => void coverage.refetch()} />
          ) : coverage.isPending ? (
            <TableSkeleton rows={1} columns={2} label={m.common_loading()} />
          ) : null}
        </>
      ),
    },
    {
      id: "projects",
      title: m.nav_projects(),
      content: (
        <>
          <KeyValueList items={[{ label: m.nav_projects(), value: row.projects.length > 0 ? <ProjectLinks projects={row.projects} /> : m.sessions_no_project() }]} />
          {projects.error ? <ActionError message={readFailureText(m, projects.error)} onRetry={() => void projects.refetch()} /> : null}
        </>
      ),
    },
  ]
  return (
    <>
      <DetailPage
        path={path}
        title={target.commonName ? `${target.designation} · ${target.commonName}` : target.designation}
        status={<ActionToggle label={m.targets_favourite()} pressed={row.favourite} action={fav} icon={Star} pressedIconClassName="fill-warning text-warning" runner={runner} />}
        statusFeedback={runner.feedback}
        actions={[planAction, addToProjectAction, newProjectAction]}
        menu={{ label: m.target_menu(), items: [exportAction] }}
        sections={sections}
        aside={aside}
        alignColumns
      />
      {runner.dialog}
      {open.length > 0 ? <AddToProjectDialog projects={open} coverage={coverage} open={dialog === "project"} onOpenChange={(next) => setDialog(next ? "project" : null)} /> : null}
      {basis ? <RemindersDialog targetId={target.id} projectId={criteria.projectId} criteria={criteria.values} open={dialog === "reminders"} onOpenChange={(open) => setDialog(open ? "reminders" : null)} onManageSites={() => void navigate({ to: "/settings/sites" })} addSite={AddSite ? <AddSite /> : undefined} /> : null}
      {windowQuery && keys.length > 0 ? <ExportCalendarDialog selection={{ query: windowQuery, windowKeys: keys }} open={dialog === "export"} onOpenChange={(open) => setDialog(open ? "export" : null)} /> : null}
    </>
  )
}

/** The Target's open Projects as links, joined in the locale's words ("A and B" en-GB, "A e B" pt-BR). */
function ProjectLinks({ projects }: { projects: readonly { projectId: string; name: string }[] }) {
  let next = 0
  return formatListParts(projects.map((p) => p.name)).map((part, k) => {
    if (part.type !== "element") return <Fragment key={k}>{part.value}</Fragment>
    const project = projects[next++]
    if (!project) return null
    return (
      <Link key={k} to="/projects/$projectId" params={{ projectId: project.projectId }} className="underline underline-offset-2">
        {project.name}
      </Link>
    )
  })
}

function tonightItems(
  m: Messages,
  row: TargetRow_Serialize,
  basis: TargetsBasis_Serialize | null,
  moon: NightMoon_Serialize | null,
  darkness: DarknessWindow_Serialize | null,
  grades: ReturnType<typeof goalGradesFor> | null,
  fits: RigFitRead[],
  curves: PlanMoonAvoidance | null,
): KeyValueItem[] {
  const unknown = <Unknown reason={row.unknownReason} />
  const items: KeyValueItem[] = [
    { label: m.plan_site(), value: basis ? `${basis.site.name} · ${basis.timeZone}` : unknown },
    { label: m.tonight_night(), value: basis ? formatNight(basis.night, true) : unknown },
    { label: m.targets_max_alt(), value: row.maxAltitudeDeg === null ? unknown : formatDegrees(row.maxAltitudeDeg, 0) },
    { label: m.tonight_img_time(), value: imgTimeText(m, row) ?? unknown },
    {
      label: m.domain_suitable_filters(),
      value:
        row.bands.length === 0 ? (
          unknown
        ) : (
          <>
            <GradeBadges grades={bandGrades(row.bands)} wrap />
            {row.recommendation ? <> <RecommendationBadge recommendation={row.recommendation} /></> : null}
            {curves ? <> <WhyGuidance m={m} bands={row.bands.map((b) => b.band)} curves={curves} /></> : null}
          </>
        ),
    },
    ...fits.map(({ rig, read }) => ({ label: fits.length > 1 ? m.targets_fit_rig({ rig: rig.name }) : m.targets_fit(), value: fitValue(m, rig.id, read) })),
    { label: m.tonight_lunar(), value: row.lunarSeparationDeg === null ? unknown : formatDegrees(row.lunarSeparationDeg, 0) },
  ]
  const moonLine = moon ? moonTonight(moon) : null
  if (basis) items.push({ label: m.plan_dark(), value: <DarkLine darkness={darknessTonight(darkness)} timeZone={basis.timeZone} bare /> })
  if (moonLine && basis) items.push({ label: m.tonight_moon(), value: <MoonLine moon={moonLine} timeZone={basis.timeZone} bare /> })
  if (row.moonPenalty && basis) items.push({ label: m.moon_penalty_label(), value: <><MoonPenaltyNight series={row.moonPenalty} darkness={darknessTonight(darkness)} timeZone={basis.timeZone} costs /><br /><MoonPenaltyLegend limits={MOON_LIMITS} /></> })
  if (grades && grades.length > 0) {
    const badges: GradeBadge[] = grades.flatMap((g) => (g.band && g.grade ? [{ band: g.band, grade: g.grade }] : []))
    items.push({ label: m.targets_goal_grades(), value: <GradeBadges grades={badges.length > 0 ? badges : null} wrap /> })
  }
  return items
}

interface RigFitRead {
  rig: { id: string; name: string }
  read: { data?: { row: TargetRow_Serialize }; error: unknown }
}

function fitValue(m: Messages, rigId: string, read: RigFitRead["read"]) {
  if (read.error) return "–"
  if (!read.data) return m.common_loading()
  const fit = read.data.row.fit.find((f) => f.equipmentId === rigId)?.fit
  if (!fit) return "–"
  const words = fitText(m, fit)
  return words.unknown ? <UnknownValue label="-" reason={words.text} /> : words.text
}

function noWindowText(m: Messages, reason: NoWindowReason): string {
  switch (reason) {
    case "never_dark":
      return m.targets_no_window_never_dark()
    case "target_never_above":
      return m.targets_no_window_too_low()
    case "moon_excluded":
      return m.targets_no_window_moon()
    case "shorter_than_minimum":
      return m.targets_no_window_short()
    case "no_overlap":
      return m.targets_no_window_no_overlap()
    case "below_minimum_altitude":
      return m.targets_no_window_below_minimum()
  }
}

function nightText(m: Messages, night: NightPlan_Serialize): string {
  if (night.windows.length > 0) return night.windows.map((w) => windowText(m, w)).join("; ")
  return night.noWindowReason ? noWindowText(m, night.noWindowReason) : m.plan_night_empty({ night: formatNight(night.night) })
}

function windowsContent(m: Messages, basis: TargetsBasis_Serialize | null, windows: { data?: WindowSet_Serialize; error: unknown; refetch: () => Promise<unknown> }) {
  if (!basis) return <Unknown reason="no_site" />
  if (windows.error) return <ActionError message={readFailureText(m, windows.error)} onRetry={() => void windows.refetch()} />
  const set = windows.data
  if (!set) return <TableSkeleton rows={3} columns={2} label={m.common_loading()} />
  if (set.unavailableReason) return <Unknown reason={set.unavailableReason} />
  return <KeyValueList items={set.nights.map((night) => ({ label: formatNight(night.night), value: nightText(m, night) }))} />
}

interface GapRow {
  id: string
  project: string
  part: string
  gap: GoalGap
}

function amountText(gap: GoalGap, which: "inProject" | "captured"): string {
  const goal = gap.goal
  const tally = gap[which].tally
  if (goal.kind === "integration") return tally.seconds === null ? "–" : formatHours(tally.seconds)
  return formatCount(tally.frames)
}

function goalText(m: Messages, gap: GoalGap): string {
  const goal = gap.goal
  if (goal.kind === "integration") return formatHours(goal.goalSeconds)
  return m.target_goal_frames({ count: formatCount(goal.goalFrames) })
}

function remainingText(m: Messages, gap: GoalGap): string {
  if (gap.met) return m.status_met()
  const r = gap.remaining
  if (r.kind === "integration") return r.seconds === null ? "–" : formatHours(r.seconds)
  return m.target_goal_frames({ count: formatCount(r.frames) })
}

function gapRows(projects: ProjectGaps[]): GapRow[] {
  return projects.flatMap((p) => [
    ...p.gaps.map((gap) => ({ id: `${p.projectId}:${gap.goal.id}`, project: p.projectName, part: p.name ?? p.designation, gap })),
    ...p.panels.flatMap((panel) => panel.gaps.map((gap) => ({ id: `${p.projectId}:${panel.groupId}:${gap.goal.id}`, project: p.projectName, part: panel.name, gap }))),
  ])
}

/** Each open Project's per-channel goal gap, with its "in project" and "captured" amounts (PLAN-FR-02). */
function goalsSection(m: Messages, newProjectAction: Action, read: { data?: ProjectGaps[]; error: unknown; isPending: boolean; refetch: () => Promise<unknown> }): DetailSection {
  const rows = gapRows(read.data ?? [])
  const noGoals = rows.length === 0 && !read.isPending && !read.error
  const columns: Column<GapRow>[] = [
    { id: "project", header: m.project_noun(), rowHeader: true, truncate: true, sortValue: (r) => r.project, cell: (r) => r.project },
    { id: "part", header: m.targets_panel(), truncate: true, sortValue: (r) => r.part, cell: (r) => r.part },
    { id: "channel", header: m.project_col_channels(), sortValue: (r) => ("channel" in r.gap.goal ? (r.gap.goal.channel ?? "") : ""), cell: (r) => ("channel" in r.gap.goal ? (r.gap.goal.channel ?? m.palette_session_no_filter()) : "–") },
    { id: "goal", header: m.project_goals_title(), sortValue: (r) => goalText(m, r.gap), cell: (r) => goalText(m, r.gap) },
    { id: "in-project", header: m.project_in_project(), align: "right", sortValue: (r) => r.gap.inProject.tally.frames, cell: (r) => amountText(r.gap, "inProject") },
    { id: "captured", header: m.project_captured(), align: "right", sortValue: (r) => r.gap.captured.tally.frames, cell: (r) => amountText(r.gap, "captured") },
    { id: "remaining", header: m.targets_still_needed(), align: "right", sortValue: (r) => (r.gap.met ? 0 : 1), cell: (r) => remainingText(m, r.gap) },
  ]
  return {
    id: "goals",
    title: m.plan_goals(),
    count: rows.length,
    flush: true,
    content: noGoals ? (
      <EmptyState icon={FolderPlus} title={m.targets_no_open_goals()} action={<ActionButton action={newProjectAction} />} />
    ) : (
      <BoxTable
        label={m.plan_goals()}
        rows={rows}
        columns={columns}
        getRowId={(r) => r.id}
        loading={read.isPending}
        error={read.error ? { message: readFailureText(m, read.error), onRetry: () => void read.refetch() } : undefined}
        empty={m.targets_no_open_goals()}
      />
    ),
  }
}

function identityItems(m: Messages, row: TargetRow_Serialize): KeyValueItem[] {
  const t = row.target
  const coordinates = t.coordinates
  return [
    { label: m.targets_designation(), value: t.designation },
    { label: m.target_aliases(), value: t.aliases.length > 0 ? formatList(t.aliases.map((a) => a.text)) : "–" },
    { label: m.targets_type(), value: t.objectType },
    { label: m.target_coordinates(), value: coordinates ? coordinatesText(coordinates) : <Unknown reason="target_coordinates_unknown" /> },
    { label: m.target_angular_size(), value: (t.angularSize ? angularText(t.angularSize) : null) ?? m.target_size_unknown() },
  ]
}

/** "0h 42m 43s +41° 16′ 12″ · ICRS": the frame is an acronym, so it reads in capitals. */
function coordinatesText(c: SkyCoordinates): string {
  return c.raDeg !== null && c.decDeg !== null ? `${formatRa(c.raDeg)} ${formatDec(c.decDeg)} · ${c.frame.toUpperCase()}` : "–"
}

/** "178′ × 140′", or the major axis alone. */
function angularText(size: AngularSize): string | null {
  if (size.majorArcmin === null) return null
  return size.minorArcmin === null ? `${numberText(size.majorArcmin)}′` : `${numberText(size.majorArcmin)}′ × ${numberText(size.minorArcmin)}′`
}

interface SessionRow {
  rowId: string
  sessionId: string
  locationId: string
  channel: string
  available: boolean
  lastObservedAt: string
}

/** Each session, location and channel the coverage names, once. */
function sessionRowsOf(coverage: Parameters<typeof coverageCopies>[0]): SessionRow[] {
  return coverageCopies(coverage).map((c) => ({ ...c, rowId: JSON.stringify([c.sessionId, c.locationId, c.available, c.channel]) }))
}

/** The Target's sessions by night, filter, rig and frames; a session or rig not read yet shows a dash. */
function SessionRowsTable({ m, rows, summaries }: { m: Messages; rows: SessionRow[]; summaries: ReadonlyMap<string, SessionSummary> }) {
  const equipment = useQuery(equipmentQuery())
  const locations = useQuery(libraryQuery("libraryListLocations"))
  const locationName = (r: SessionRow) => locations.data?.find((l) => l.location.id === r.locationId)?.location.name ?? "–"
  // Same keys as useSessionSummaries, so these read the cache; only the confirmed rig association is kept.
  const ids = [...new Set(rows.map((r) => r.sessionId))]
  const reads = useQueries({ queries: ids.map((id) => libraryQuery("librarySession", id)) })
  const rigIds = new Map<string, string>()
  reads.forEach((read, i) => {
    const rig = read.data?.detail.associations.find((a) => a.kind === "equipment" && a.state === "confirmed" && a.subjectId !== null)
    if (rig) rigIds.set(ids[i]!, rig.subjectId!)
  })
  // A confirmed rig the equipment list doesn't hold stays unnamed.
  const rigName = (r: SessionRow) => equipment.data?.find((e) => e.id === rigIds.get(r.sessionId))?.name ?? null
  const night = (r: SessionRow) => {
    const summary = summaries.get(r.sessionId)
    return summary ? keyParts(summary.session.key).night : null
  }
  const columns: Column<SessionRow>[] = [
    { id: "night", header: m.session_observing_night(), rowHeader: true, sortValue: night, cell: (r) => (night(r) ? formatNight(night(r)!, true) : "–") },
    { id: "channel", header: m.run_field_filter(), sortValue: (r) => r.channel, cell: (r) => [r.channel, ...(r.available ? [] : [m.status_offline()])].join(" · ") },
    { id: "location", header: m.home_column_location(), sortValue: locationName, cell: locationName },
    {
      id: "observed",
      header: m.sessions_trashed_observed(),
      sortValue: (r) => (r.available ? "" : r.lastObservedAt),
      cell: (r) => (r.available ? "–" : formatDateTime(r.lastObservedAt)),
    },
    { id: "rig", header: m.sessions_column_rig(), sortValue: (r) => rigName(r) ?? "", cell: (r) => rigName(r) ?? "–" },
    { id: "frames", header: m.sessions_column_frames(), align: "right", sortValue: (r) => summaries.get(r.sessionId)?.captureCount ?? null, cell: (r) => (summaries.has(r.sessionId) ? formatCount(summaries.get(r.sessionId)!.captureCount) : "–") },
    { id: "duplicates", header: m.sessions_column_duplicates(), align: "right", sortValue: (r) => summaries.get(r.sessionId)?.duplicates?.copies ?? null, cell: (r) => { const s = summaries.get(r.sessionId); return s ? <DuplicatesBadge summary={s} /> : "–" } },
  ]
  return <BoxTable label={m.nav_sessions()} rows={rows} columns={columns} getRowId={(r) => r.rowId} empty={m.target_no_sessions()} />
}
