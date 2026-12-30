/**
 * Activity (LIB-FR-03, J18): the durable operations the library recorded,
 * newest first: location scans (`library_list_operations`), frame
 * measurement runs (`pix_list_measurement_runs`) and calibration master
 * adoptions (`calibration_list_adoptions`), each with its state as the
 * library last recorded it, an interrupted one included. Nothing here is
 * made up: a row is one of those records.
 *
 * The Activity store's refusals, failed saves and committed settings edits
 * (`activity_list_operations`, kinds `refusal`, `failed_save`,
 * `settings_edit`) list beside them with their outcome, subject id and
 * actor. Each read asks for its newest ACTIVITY_PAGE rows; the list searches,
 * narrows to a date range, pages and exports those rows, and names the cut
 * when a read came back full. Export waits until every read its rows come
 * from has settled with success, a refresh included (J13 S5, S6, S10, S11).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate, useSearch } from "@tanstack/react-router"
import { useEffect, useMemo, useRef, useState } from "react"
import { createRefresher, useLibraryEvent, useRefreshOnEvent } from "@/api/events"
import { ACTIVITY_CHANGED_EVENT, type ActivityOperation, type AdoptionOperation_Serialize, library, MEASUREMENT_PROGRESS_EVENT, type MeasurementRun, type NativePathWire, type ReminderDelivery_Serialize, SCAN_PROGRESS_EVENT, type ScanOperation } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column, StepLink } from "@/components/app/contracts"
import { ActionButton } from "@/components/app/actions"
import { DateText } from "@/components/app/data"
import { DateField } from "@/components/app/fields"
import { useFollowLink } from "@/components/app/links"
import { libraryCodeMessage, readFailureText } from "@/components/app/run-result"
import { StatusBadge, type StatusValue, statusMeta } from "@/components/app/status"
import { ListPage } from "@/components/templates/list-page"
import { formatBytes, formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { jobId, workTitle } from "@/components/domain/running-work"
import { describeChange } from "./activity-change"
import { ACTIVITY_PAGE, activityFeedQuery, adoptionsQuery, dashboardQuery, locationsQuery, measurementRunsQuery, reminderStatusQuery, runningActivityQuery, scansQuery } from "./queries"

type Outcome = StatusValue<"operation">

interface Entry {
  id: string
  what: string
  /** The operation's state; null for a reminder, whose state is words (`outcomeText`), never a badge that could read as delivered. */
  outcome: Outcome | null
  outcomeText?: string
  /** Per-item counts of an archive or transfer, empty for the rest. */
  detail?: string
  /** What an Activity store row affected: its kind and id (FR-133). */
  entity?: string
  /** Who performed an Activity store row. */
  actor?: string
  startedAt: string | null
  finishedAt: string | null
  /** A scan a restart stopped: Retry rescans its stopped scope, which holds every incomplete one (FR-039). */
  retry?: { locationId: string; scope: NativePathWire }
  /** The Project an Activity store row or archive names as its subject, for `?project=`. */
  project?: string
  /** Where the operation's subject opens (J13 S3, FR-026); absent when the record names none. */
  open?: StepLink
}

const SCAN_OUTCOME: Record<ScanOperation["state"], Outcome> = { running: "running", completed: "succeeded", partial: "partial", failed: "failed", canceled: "canceled" }
const RUN_OUTCOME: Record<MeasurementRun["state"], Outcome> = { running: "running", completed: "succeeded", canceled: "canceled", interrupted: "interrupted", failed: "failed" }
const ADOPTION_OUTCOME: Record<AdoptionOperation_Serialize["state"], Outcome> = { running: "running", completed: "succeeded", failed: "failed", interrupted: "interrupted" }

/** The archive and transfer operations of the common feed, with what became of each item (J28 S5, S6). */
function archiveEntries(m: Messages, feed: ActivityOperation[]): Entry[] {
  return feed
    .filter((op) => op.kind === "project_archive" || op.kind === "transfer" || op.kind === "duplicate_scan")
    .map((op) => {
      if (op.kind === "duplicate_scan") {
        const found = op.duplicates
        const detail = !found ? undefined : found.copies === 0 ? m.storage_no_duplicates() : m.issue_duplicates({ count: found.copies, bytes: formatBytes(found.bytes) })
        return { id: `${op.kind}:${op.id}`, what: m.storage_scan(), outcome: op.status, startedAt: op.startedAt, finishedAt: op.settledAt, detail }
      }
      const count = (outcome: string) => op.itemOutcomes.filter((i) => i.outcome === outcome).length
      const detail = op.itemOutcomes.length === 0 ? undefined : m.activity_item_counts({ done: formatCount(count("succeeded")), failed: formatCount(count("failed")), skipped: formatCount(count("skipped")) })
      const what = op.kind === "transfer" ? m.activity_transfer() : m.op_archive_title({ name: op.subject?.label ?? "–" })
      return { id: `${op.kind}:${op.id}`, what, outcome: op.status, startedAt: op.startedAt, finishedAt: op.settledAt, detail, project: projectOf(op), open: op.subject?.kind === "project" && op.subject.id ? { to: "/projects/$projectId", params: { projectId: op.subject.id } } : undefined }
    })
}

const projectOf = (op: ActivityOperation) => (op.subject?.kind === "project" ? (op.subject.id ?? undefined) : undefined)

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-/i

/** Confirmed regroups: the frames a correction moved and the sessions it replaced (LIB-FR-12). */
function regroupEntries(m: Messages, feed: ActivityOperation[]): Entry[] {
  return feed
    .filter((op) => op.kind === "regroup" && op.lineage !== null)
    .map((op) => {
      const lineage = op.lineage as NonNullable<ActivityOperation["lineage"]>
      const moves = lineage.moves ?? []
      const summary = m.activity_regroup_detail({ count: lineage.movedAssets.length, moved: formatCount(lineage.movedAssets.length), from: formatCount(lineage.predecessors.length), to: formatCount(lineage.successors.length) })
      // A move names its sessions by id; list them only when they read as names, otherwise the counts say it.
      const readable = moves.every((move) => ![move.from, move.to, ...move.assets].some((id) => UUID.test(id)))
      const detail = moves.length === 0 || !readable ? summary : moves.map((move) => m.activity_regroup_move({ from: move.from, to: move.to, count: formatCount(move.assets.length), frames: move.assets.join(", ") })).join("; ")
      return { id: `regroup:${op.id}`, what: m.activity_regroup(), outcome: op.status, startedAt: op.startedAt, finishedAt: op.settledAt, detail }
    })
}

/** The kept-View links an archive repointed for one Project (STO-FR-06). */
function repointEntries(m: Messages, feed: ActivityOperation[]): Entry[] {
  return feed
    .filter((op) => op.kind === "view_repoint")
    .map((op) => ({
      id: `view_repoint:${op.id}`,
      what: m.archive_repointed_title({ name: op.subject?.label ?? "–" }),
      outcome: op.status,
      detail: op.itemOutcomes.length === 0 ? undefined : m.archive_repointed_detail({ count: op.itemOutcomes.length, n: formatCount(op.itemOutcomes.length) }),
      entity: op.subject ? m.settings_joined({ first: named(SUBJECT_KIND, m, op.subject.kind), second: op.subject.id ?? "–" }) : undefined,
      project: projectOf(op),
      startedAt: op.startedAt,
      finishedAt: op.settledAt,
      open: op.subject?.kind === "project" && op.subject.id ? { to: "/projects/$projectId" as const, params: { projectId: op.subject.id } } : undefined,
    }))
}

const REMINDER_STATE: Record<ReminderDelivery_Serialize["state"], (m: Messages) => string> = {
  sending: (m) => m.activity_reminder_sending(),
  // The OS accepted the request: that does not prove the notice was seen.
  submitted: (m) => m.activity_reminder_submitted(),
  failed: (m) => m.status_failed(),
  uncertain: (m) => m.status_uncertain(),
  missed: (m) => m.activity_reminder_missed(),
}

function reminderEntries(m: Messages, deliveries: ReminderDelivery_Serialize[]): Entry[] {
  return deliveries.map((d) => ({
    id: `reminder:${d.windowKey}`,
    what: m.settings_joined({ first: m.activity_reminder(), second: m.plan_reminder_detail({ night: formatNight(d.night), site: d.siteName }) }),
    outcome: null,
    outcomeText: REMINDER_STATE[d.state](m),
    startedAt: d.createdAt,
    finishedAt: d.state === "sending" ? null : d.updatedAt,
  }))
}

/** The actions the Activity store records, in the reader's language; an action this build does not know shows as recorded. */
const RECORD_ACTION: Record<string, (m: Messages) => string> = {
  naming_save: (m) => m.activity_action_naming_save(),
  naming_restore_defaults: (m) => m.activity_action_naming_restore_defaults(),
  lookup_provider_save: (m) => m.activity_action_lookup_provider_save(),
  library_location_save: (m) => m.activity_action_library_location_save(),
  archive_default_set: (m) => m.activity_action_archive_default_set(),
  library_equipment_save: (m) => m.activity_action_library_equipment_save(),
  planning_site_save: (m) => m.activity_action_planning_site_save(),
  planning_criteria_save: (m) => m.activity_action_planning_criteria_save(),
  prepare_profile_save: (m) => m.activity_action_prepare_profile_save(),
  goal_template_save: (m) => m.activity_action_goal_template_save(),
  workflow_settings_save: (m) => m.activity_action_workflow_settings_save(),
  planning_save_reminder_lead_time: (m) => m.activity_action_planning_save_reminder_lead_time(),
  project_close: (m) => m.stepflow_close_project(),
  project_create: (m) => m.activity_action_project_create(),
  target_confirm: (m) => m.activity_action_target_confirm(),
  target_auto_confirm: (m) => m.activity_action_target_auto_confirm(),
  rig_confirm: (m) => m.activity_action_rig_confirm(),
}
const SUBJECT_KIND: Record<string, (m: Messages) => string> = {
  settings: (m) => m.nav_settings(),
  project: (m) => m.activity_destination_project(),
}
const ACTOR: Record<NonNullable<ActivityOperation["actor"]>, (m: Messages) => string> = {
  user: (m) => m.activity_actor_user(),
  system: (m) => m.activity_actor_system(),
}
/** An action this build has no words for reads as its name with spaces, never the stored identifier. */
const named = (labels: Record<string, (m: Messages) => string>, m: Messages, key: string) => (Object.hasOwn(labels, key) ? labels[key]!(m) : key.replaceAll("_", " "))
/** Actions whose label already names what changed, so the subject label (stored in English) is not repeated. */
const SELF_NAMED = new Set(["library_location_save", "archive_default_set", "library_equipment_save", "planning_site_save", "planning_criteria_save", "prepare_profile_save", "goal_template_save", "workflow_settings_save", "planning_save_reminder_lead_time"])

/** The refusals, failed saves and settings edits of the common feed, each with what it did to its subject, which subject and who did it. */
function recordEntries(m: Messages, feed: ActivityOperation[]): Entry[] {
  return feed
    .filter((op) => op.kind === "refusal" || op.kind === "failed_save" || op.kind === "settings_edit" || op.kind === "created")
    .map((op) => ({
      id: `record:${op.id}`,
      what: op.action && SELF_NAMED.has(op.action) ? named(RECORD_ACTION, m, op.action) : m.settings_joined({ first: op.action ? named(RECORD_ACTION, m, op.action) : "–", second: op.subject?.label || "–" }),
      outcome: null,
      outcomeText: op.kind === "settings_edit" || op.kind === "created" ? m.activity_applied() : op.kind === "refusal" ? m.activity_refused() : m.status_failed(),
      // A refusal stores its error's code; it reads as the message the failed action showed.
      detail: op.change ? describeChange(m, op.change.before, op.change.after) : op.reasons.map((reason) => libraryCodeMessage(m, reason) ?? reason).join("; ") || undefined,
      entity: op.subject ? m.settings_joined({ first: named(SUBJECT_KIND, m, op.subject.kind), second: op.subject.id ?? "–" }) : undefined,
      actor: op.actor ? ACTOR[op.actor](m) : undefined,
      project: projectOf(op),
      startedAt: op.startedAt,
      finishedAt: op.settledAt,
    }))
}

/** Every listed operation as one entry, newest first. */
export function activityEntries(
  m: Messages,
  scans: ScanOperation[],
  runs: MeasurementRun[],
  adoptions: AdoptionOperation_Serialize[],
  names: ReadonlyMap<string, string>,
  feed: ActivityOperation[] = [],
  deliveries: ReminderDelivery_Serialize[] = [],
): Entry[] {
  const entries: Entry[] = [
    ...archiveEntries(m, feed),
    ...regroupEntries(m, feed),
    ...recordEntries(m, feed),
    ...repointEntries(m, feed),
    ...reminderEntries(m, deliveries),
    ...scans.map((s): Entry => {
      const what = m.op_index_title_one({ name: names.get(s.locationId) ?? "–" })
      const open: StepLink = { to: "/settings/locations", search: { locationId: s.locationId } }
      if (s.interruptedScope) {
        return { id: `scan:${s.id}`, what, outcome: "interrupted", detail: m.home_scan_interrupted(), startedAt: s.startedAt, finishedAt: s.finishedAt, retry: { locationId: s.locationId, scope: s.interruptedScope }, open }
      }
      return { id: `scan:${s.id}`, what, outcome: SCAN_OUTCOME[s.state], startedAt: s.startedAt, finishedAt: s.finishedAt, open }
    }),
    ...runs.map((r) => ({ id: `measure:${r.operationId}`, what: m.op_measure_title(), outcome: RUN_OUTCOME[r.state], startedAt: r.startedAt, finishedAt: r.finishedAt })),
    ...adoptions.map((a) => ({ id: `adopt:${a.id}`, what: m.activity_adopt_master(), outcome: ADOPTION_OUTCOME[a.state], startedAt: a.startedAt, finishedAt: a.finishedAt })),
  ]
  return entries.sort((a, b) => (b.startedAt ?? "").localeCompare(a.startedAt ?? ""))
}

const PAGE_ROWS = 50

const outcomeLabel = (e: Entry) => e.outcomeText ?? (e.outcome ? statusMeta("operation", e.outcome).label : "")

/** Local midnight that starts `date` (`YYYY-MM-DD`), in ms; `days` later moves it whole calendar days, so a clock change never shifts it by an hour. */
const dayStart = (date: string, days = 0) => {
  const [year, month, day] = date.split("-").map(Number)
  return new Date(year!, month! - 1, day! + days).getTime()
}

/** The entries whose text holds `query` (any case) and that started on or after the day `from` and before the local midnight after the day `to` (local dates, `YYYY-MM-DD`; empty for no bound). */
export function filterEntries(rows: Entry[], query: string, from: string, to: string): Entry[] {
  const needle = query.trim().toLowerCase()
  const since = from ? dayStart(from) : null
  const until = to ? dayStart(to, 1) : null
  return rows.filter((e) => {
    const at = e.startedAt ? Date.parse(e.startedAt) : Number.NaN
    if ((since !== null || until !== null) && Number.isNaN(at)) return false
    if ((since !== null && at < since) || (until !== null && at >= until)) return false
    return needle === "" || [e.what, outcomeLabel(e), e.detail ?? "", e.entity ?? "", e.actor ?? ""].some((text) => text.toLowerCase().includes(needle))
  })
}

const csvCell = (text: string) => `"${text.replaceAll('"', '""')}"`

/** The rows as CSV, one line per entry, headers first. */
function entriesCsv(m: Messages, rows: Entry[]): string {
  const lines = [[m.activity_what(), m.activity_outcome(), m.activity_detail(), m.activity_entity(), m.activity_actor(), m.activity_when()], ...rows.map((e) => [e.what, outcomeLabel(e), e.detail ?? "", e.entity ?? "", e.actor ?? "", e.startedAt ?? ""])]
  return `${lines.map((line) => line.map(csvCell).join(",")).join("\r\n")}\r\n`
}

function columns(m: Messages): Column<Entry>[] {
  return [
    { id: "what", header: m.activity_what(), rowHeader: true, truncate: true, sortValue: (e) => e.what, cell: (e) => e.what },
    { id: "outcome", header: m.activity_outcome(), sortValue: (e) => e.outcome ?? e.outcomeText ?? null, cell: (e) => (e.outcome ? <StatusBadge kind="operation" value={e.outcome} /> : e.outcomeText) },
    { id: "detail", header: m.activity_detail(), truncate: true, sortValue: (e) => e.detail ?? null, cell: (e) => e.detail ?? "–" },
    { id: "entity", header: m.activity_entity(), truncate: true, hideable: true, sortValue: (e) => e.entity ?? null, cell: (e) => e.entity ?? "–" },
    { id: "actor", header: m.activity_actor(), sortValue: (e) => e.actor ?? null, cell: (e) => e.actor ?? "–" },
    { id: "when", header: m.activity_when(), truncateMin: "date", sortValue: (e) => e.startedAt, cell: (e) => (e.startedAt ? <DateText at={e.startedAt} /> : "–") },
    { id: "finished", header: m.status_finished(), truncateMin: "date", sortValue: (e) => e.finishedAt, cell: (e) => (e.finishedAt ? <DateText at={e.finishedAt} /> : "–") },
  ]
}

export function ActivityPage() {
  const m = useMessages()
  const follow = useFollowLink()
  const scans = useQuery(scansQuery())
  const runs = useQuery(measurementRunsQuery())
  const adoptions = useQuery(adoptionsQuery())
  const locations = useQuery(locationsQuery())
  // `?running=1` (Home's "All N jobs"): the jobs Home counts, every kind, none finished.
  const search = useSearch({ strict: false }) as { running?: unknown; project?: unknown }
  const navigate = useNavigate()
  const runningOnly = String(search.running) === "1"
  // `?project=` (a Project's History): only the rows that name that Project as their subject. The library filters before it pages.
  const projectId = typeof search.project === "string" && search.project !== "" ? search.project : null
  const feed = useQuery(activityFeedQuery(projectId))
  // Poll only the running rows; the feed is read again when that set changes, so a run that just ended shows its outcome.
  const running = useQuery(runningActivityQuery())
  const client = useQueryClient()
  const runningIds = running.data?.map((op) => op.id).sort().join(",")
  const seen = useRef(runningIds)
  useEffect(() => {
    if (seen.current === runningIds) return
    seen.current = runningIds
    void client.invalidateQueries({ queryKey: libraryKey("activityListOperations") })
  }, [client, runningIds])
  const reminders = useQuery(reminderStatusQuery())
  const retry = (e: Entry): Action | null => {
    if (!e.retry) return null
    const { locationId, scope } = e.retry
    return {
      id: "retry",
      label: m.verb_retry(),
      run: async () => {
        const result = await library.libraryRetryScope(locationId, scope)
        if (result.ok) await client.invalidateQueries({ queryKey: libraryKey("libraryListOperations") })
        return result
      },
    }
  }
  useRefreshOnEvent(SCAN_PROGRESS_EVENT, libraryKey("libraryListOperations"))
  // The feed is read once on mount; attaching must not start a second read, so only events refresh it.
  const refreshFeed = useMemo(() => createRefresher(client, () => libraryKey("activityListOperations")), [client])
  useLibraryEvent(ACTIVITY_CHANGED_EVENT, () => void refreshFeed())
  useRefreshOnEvent(ACTIVITY_CHANGED_EVENT, libraryKey("activityRunningOperations"))
  useRefreshOnEvent(MEASUREMENT_PROGRESS_EVENT, libraryKey("pixListMeasurementRuns"))
  const dashboard = useQuery({ ...dashboardQuery(), enabled: runningOnly })
  const reads = runningOnly ? [dashboard] : [scans, runs, adoptions, locations, feed, running, reminders]
  const failed = reads.find((read) => read.isError)
  // Export writes every row the filters match, so it waits until every read its rows come from has settled with success:
  // a refresh still in flight could still fail, and the CSV would mix fresh rows with stale ones. The running poll adds no rows.
  const complete = (runningOnly ? [dashboard] : [scans, runs, adoptions, locations, feed, reminders]).every((read) => read.isSuccess && !read.isFetching)
  const names = new Map((locations.data ?? []).map((l) => [l.location.id, l.location.name]))
  const all: Entry[] = runningOnly
    ? (dashboard.data?.runningWork ?? []).filter((w) => w.kind !== "import").map((w) => ({ id: jobId(w), what: workTitle(m, w), outcome: "running" as const, startedAt: ("startedAt" in w ? w.startedAt : null) ?? null, finishedAt: null }))
    : scans.data && runs.data && adoptions.data ? activityEntries(m, scans.data, runs.data, adoptions.data, names, feed.data, reminders.data?.deliveries) : []
  const rows = projectId ? all.filter((e) => e.project === projectId) : all
  // A read that came back full holds only its newest rows: the list says so rather than passing them off as the whole history.
  const full = !runningOnly && (projectId ? [feed.data] : [scans.data, runs.data, adoptions.data, feed.data, reminders.data?.deliveries]).some((list) => (list?.length ?? 0) >= ACTIVITY_PAGE)
  const [query, setQuery] = useState("")
  const [from, setFrom] = useState("")
  const [to, setTo] = useState("")
  const [page, setPage] = useState(0)
  const shown = useMemo(() => filterEntries(rows, query, from, to), [rows, query, from, to])
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_ROWS))
  const at = Math.min(page, pages - 1)
  const first = at * PAGE_ROWS
  const pageRange = m.activity_page_range({ from: formatCount(Math.min(first + 1, shown.length)), to: formatCount(Math.min(first + PAGE_ROWS, shown.length)), total: formatCount(shown.length) })
  const exportBlocked = failed ? readFailureText(m, failed.error) : !complete ? m.common_loading() : shown.length === 0 ? m.activity_empty_operations() : null
  return (
    <ListPage
      title={m.nav_activity()}
      summary={m.activity_entry_count({ count: shown.length, n: formatCount(shown.length) })}
      notice={full ? { tone: "info", title: m.settings_gap_refusals_paged({ n: formatCount(ACTIVITY_PAGE) }) } : undefined}
      context={
        <>
          {projectId && <ActionButton action={{ id: "clear-project", label: m.targets_clear_project(), run: () => void navigate({ to: "/activity", search: {} }) }} />}
          <DateField label={m.activity_range_from()} value={from} onChange={(value) => { setFrom(value); setPage(0) }} />
          <DateField label={m.activity_range_to()} value={to} onChange={(value) => { setTo(value); setPage(0) }} />
        </>
      }
      actions={[
        { id: "activity-export", label: m.activity_export(), run: () => library.activityExport("activity.csv", entriesCsv(m, shown)), unavailable: exportBlocked ? { action: m.activity_export(), reason: exportBlocked, blockers: [] } : undefined },
        { id: "activity-previous", label: m.activity_previous(), run: () => setPage(at - 1), unavailable: at === 0 ? { action: m.activity_previous(), reason: pageRange, blockers: [] } : undefined },
        { id: "activity-next", label: m.activity_next(), run: () => setPage(at + 1), unavailable: at >= pages - 1 ? { action: m.activity_next(), reason: pageRange, blockers: [] } : undefined },
      ]}
      table={{
        label: m.activity_caption(),
        rows: shown.slice(first, first + PAGE_ROWS),
        columns: columns(m),
        getRowId: (e) => e.id,
        rowLabel: (e) => e.what,
        primaryRowAction: retry,
        rowActions: (e) => (e.open ? [{ id: "open", label: m.verb_open(), run: () => follow(e.open as StepLink) }] : []),
        toolbar: {
          search: { label: m.activity_search(), value: query, onChange: (value) => { setQuery(value); setPage(0) } },
        },
        loading: !failed && rows.length === 0 && reads.some((read) => read.isPending),
        error: failed ? { message: readFailureText(m, failed.error), onRetry: () => reads.forEach((read) => void read.refetch()) } : undefined,
        empty: m.activity_empty_operations(),
      }}
    />
  )
}
