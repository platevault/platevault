/**
 * Activity (LIB-FR-03, J18): the durable operations the library recorded,
 * newest first: location scans (`library_list_operations`), frame
 * measurement runs (`pix_list_measurement_runs`) and calibration master
 * adoptions (`calibration_list_adoptions`), each with its state as the
 * library last recorded it, an interrupted one included. Nothing here is
 * made up: a row is one of those records.
 *
 * The library keeps no history of refusals and failed saves yet, so the
 * page names that gap instead of listing any.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useSearch } from "@tanstack/react-router"
import { useEffect, useRef } from "react"
import { useRefreshOnEvent } from "@/api/events"
import { type ActivityOperation, type AdoptionOperation_Serialize, MEASUREMENT_PROGRESS_EVENT, type MeasurementRun, type ReminderDelivery_Serialize, library, SCAN_PROGRESS_EVENT, type NativePathWire, type ScanOperation } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column, StepLink } from "@/components/app/contracts"
import { DateText } from "@/components/app/data"
import { useFollowLink } from "@/components/app/links"
import { StatusBadge, type StatusValue } from "@/components/app/status"
import { ListPage } from "@/components/templates/list-page"
import { formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { jobId, workTitle } from "@/components/domain/running-work"
import { readError } from "./parts"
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
  startedAt: string | null
  finishedAt: string | null
  /** A scan a restart stopped: Retry rescans its stopped scope, which holds every incomplete one (FR-039). */
  retry?: { locationId: string; scope: NativePathWire }
  /** Where the operation's subject opens (J13 S3, FR-026); absent when the record names none. */
  open?: StepLink
}

const SCAN_OUTCOME: Record<ScanOperation["state"], Outcome> = { running: "running", completed: "succeeded", partial: "partial", failed: "failed", canceled: "canceled" }
const RUN_OUTCOME: Record<MeasurementRun["state"], Outcome> = { running: "running", completed: "succeeded", canceled: "canceled", interrupted: "interrupted", failed: "failed" }
const ADOPTION_OUTCOME: Record<AdoptionOperation_Serialize["state"], Outcome> = { running: "running", completed: "succeeded", failed: "failed", interrupted: "interrupted" }

/** The archive and transfer operations of the common feed, with what became of each item (J28 S5, S6). */
function archiveEntries(m: Messages, feed: ActivityOperation[]): Entry[] {
  return feed
    .filter((op) => op.kind === "project_archive" || op.kind === "transfer")
    .map((op) => {
      const count = (outcome: string) => op.itemOutcomes.filter((i) => i.outcome === outcome).length
      const detail = op.itemOutcomes.length === 0 ? undefined : m.activity_item_counts({ done: formatCount(count("succeeded")), failed: formatCount(count("failed")), skipped: formatCount(count("skipped")) })
      const what = op.kind === "transfer" ? m.activity_transfer() : m.op_archive_title({ name: op.subject?.label ?? "–" })
      return { id: `${op.kind}:${op.id}`, what, outcome: op.status, startedAt: op.startedAt, finishedAt: op.settledAt, detail, open: op.subject?.kind === "project" && op.subject.id ? { to: "/projects/$projectId", params: { projectId: op.subject.id } } : undefined }
    })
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
    ...reminderEntries(m, deliveries),
    ...scans.map((s): Entry => {
      const what = m.op_index_title_one({ name: names.get(s.locationId) ?? "–" })
      const open: StepLink = { to: "/settings/locations", search: { locationId: s.locationId } }
      if (s.interruptedScope) {
        return { id: `scan:${s.id}`, what, outcome: "interrupted", detail: m.op_interrupted_summary(), startedAt: s.startedAt, finishedAt: s.finishedAt, retry: { locationId: s.locationId, scope: s.interruptedScope }, open }
      }
      return { id: `scan:${s.id}`, what, outcome: SCAN_OUTCOME[s.state], startedAt: s.startedAt, finishedAt: s.finishedAt, open }
    }),
    ...runs.map((r) => ({ id: `measure:${r.operationId}`, what: m.op_measure_title(), outcome: RUN_OUTCOME[r.state], startedAt: r.startedAt, finishedAt: r.finishedAt })),
    ...adoptions.map((a) => ({ id: `adopt:${a.id}`, what: m.activity_adopt_master(), outcome: ADOPTION_OUTCOME[a.state], startedAt: a.startedAt, finishedAt: a.finishedAt })),
  ]
  return entries.sort((a, b) => (b.startedAt ?? "").localeCompare(a.startedAt ?? ""))
}

function columns(m: Messages): Column<Entry>[] {
  return [
    { id: "what", header: m.activity_what(), rowHeader: true, truncate: true, sortValue: (e) => e.what, cell: (e) => e.what },
    { id: "outcome", header: m.activity_outcome(), sortValue: (e) => e.outcome ?? e.outcomeText ?? null, cell: (e) => (e.outcome ? <StatusBadge kind="operation" value={e.outcome} /> : e.outcomeText) },
    { id: "detail", header: m.activity_detail(), truncate: true, sortValue: (e) => e.detail ?? null, cell: (e) => e.detail ?? "–" },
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
  const feed = useQuery(activityFeedQuery())
  // Poll only the running rows; the feed is read again when that set changes, so a run that just ended shows its outcome.
  const running = useQuery(runningActivityQuery())
  const client = useQueryClient()
  const runningIds = running.data?.map((op) => op.id).sort().join(",")
  const seen = useRef(runningIds)
  useEffect(() => {
    if (seen.current === runningIds) return
    seen.current = runningIds
    void client.invalidateQueries({ queryKey: activityFeedQuery().queryKey })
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
  useRefreshOnEvent(MEASUREMENT_PROGRESS_EVENT, libraryKey("pixListMeasurementRuns"))
  // `?running=1` (Home's "All N jobs"): the jobs Home counts, every kind, none finished.
  const runningOnly = String((useSearch({ strict: false }) as { running?: unknown }).running) === "1"
  const dashboard = useQuery({ ...dashboardQuery(), enabled: runningOnly })
  const reads = runningOnly ? [dashboard] : [scans, runs, adoptions, locations, feed, running, reminders]
  const failed = reads.find((read) => read.isError)
  const names = new Map((locations.data ?? []).map((l) => [l.location.id, l.location.name]))
  const rows: Entry[] = runningOnly
    ? (dashboard.data?.runningWork ?? []).filter((w) => w.kind !== "import").map((w) => ({ id: jobId(w), what: workTitle(m, w), outcome: "running" as const, startedAt: ("startedAt" in w ? w.startedAt : null) ?? null, finishedAt: null }))
    : scans.data && runs.data && adoptions.data ? activityEntries(m, scans.data, runs.data, adoptions.data, names, feed.data, reminders.data?.deliveries) : []
  const full = [scans.data, runs.data, adoptions.data].some((list) => (list?.length ?? 0) >= ACTIVITY_PAGE)
  return (
    <ListPage
      title={m.nav_activity()}
      summary={m.activity_entry_count({ count: rows.length, n: formatCount(rows.length) })}
      notice={full ? { tone: "info", title: m.settings_gap_refusals_paged({ n: formatCount(ACTIVITY_PAGE) }) } : undefined}
      table={{
        label: m.activity_caption(),
        rows,
        columns: columns(m),
        getRowId: (e) => e.id,
        rowLabel: (e) => e.what,
        primaryRowAction: retry,
        rowActions: (e) => (e.open ? [{ id: "open", label: m.verb_open(), run: () => follow(e.open as StepLink) }] : []),
        toolbar: {},
        loading: !failed && rows.length === 0 && reads.some((read) => read.isPending),
        error: failed ? { message: readError(m, failed.error), onRetry: () => reads.forEach((read) => void read.refetch()) } : undefined,
        empty: m.activity_empty_operations(),
      }}
    />
  )
}
