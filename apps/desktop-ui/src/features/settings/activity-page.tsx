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
 * `settings_edit`) list beside them with their outcome. The list searches,
 * narrows to a time range, pages and exports what it shows as CSV (J13 S5,
 * S6, S10, S11).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useEffect, useMemo, useRef, useState } from "react"
import { useRefreshOnEvent } from "@/api/events"
import { type ActivityOperation, type AdoptionOperation_Serialize, library, MEASUREMENT_PROGRESS_EVENT, type MeasurementRun, type ReminderDelivery_Serialize, SCAN_PROGRESS_EVENT, type ScanOperation } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Column } from "@/components/app/contracts"
import { DateText } from "@/components/app/data"
import { StatusBadge, type StatusValue, statusMeta } from "@/components/app/status"
import { ListPage } from "@/components/templates/list-page"
import { formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { readError } from "./parts"
import { ACTIVITY_PAGE, activityFeedQuery, adoptionsQuery, locationsQuery, measurementRunsQuery, reminderStatusQuery, runningActivityQuery, scansQuery } from "./queries"

type Outcome = StatusValue<"operation">

interface Entry {
  id: string
  what: string
  /** The operation's state; null for a reminder, whose state is words (`outcomeText`), never a badge that could read as delivered. */
  outcome: Outcome | null
  outcomeText?: string
  /** Per-item counts of an archive or transfer, empty for the rest. */
  detail?: string
  startedAt: string
  finishedAt: string | null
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
      return { id: `${op.kind}:${op.id}`, what, outcome: op.status, startedAt: op.startedAt, finishedAt: op.settledAt, detail }
    })
}

const REMINDER_STATE: Record<ReminderDelivery_Serialize["state"], (m: Messages) => string> = {
  sending: (m) => m.activity_reminder_sending(),
  // The OS accepted the request: that does not prove the notice was seen.
  submitted: (m) => m.activity_reminder_submitted(),
  failed: (m) => m.status_failed(),
  uncertain: (m) => m.status_uncertain(),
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

/** The refusals, failed saves and settings edits of the common feed, each with what it did to its subject. */
function recordEntries(m: Messages, feed: ActivityOperation[]): Entry[] {
  return feed
    .filter((op) => op.kind === "refusal" || op.kind === "failed_save" || op.kind === "settings_edit")
    .map((op) => ({
      id: `record:${op.id}`,
      what: m.settings_joined({ first: op.action ?? "–", second: op.subject?.label ?? "–" }),
      outcome: null,
      outcomeText: op.kind === "settings_edit" ? m.activity_applied() : op.kind === "refusal" ? m.activity_refused() : m.status_failed(),
      detail: op.change ? m.activity_change({ before: op.change.before, after: op.change.after }) : op.reasons.join("; ") || undefined,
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
    ...recordEntries(m, feed),
    ...reminderEntries(m, deliveries),
    ...scans.map((s) => ({ id: `scan:${s.id}`, what: m.op_index_title_one({ name: names.get(s.locationId) ?? "–" }), outcome: SCAN_OUTCOME[s.state], startedAt: s.startedAt, finishedAt: s.finishedAt })),
    ...runs.map((r) => ({ id: `measure:${r.operationId}`, what: m.op_measure_title(), outcome: RUN_OUTCOME[r.state], startedAt: r.startedAt, finishedAt: r.finishedAt })),
    ...adoptions.map((a) => ({ id: `adopt:${a.id}`, what: m.activity_adopt_master(), outcome: ADOPTION_OUTCOME[a.state], startedAt: a.startedAt, finishedAt: a.finishedAt })),
  ]
  return entries.sort((a, b) => b.startedAt.localeCompare(a.startedAt))
}

const PAGE_ROWS = 50
const RANGE_MS = { day: 86_400_000, week: 7 * 86_400_000, month: 30 * 86_400_000 } as const
type Range = keyof typeof RANGE_MS

const outcomeLabel = (e: Entry) => e.outcomeText ?? (e.outcome ? statusMeta("operation", e.outcome).label : "")

/** The entries whose text holds `query` (any case) and that started inside `range`, as of `now`. */
export function filterEntries(rows: Entry[], query: string, range: Range | "", now: number): Entry[] {
  const needle = query.trim().toLowerCase()
  const since = range ? now - RANGE_MS[range] : null
  return rows.filter((e) => (since === null || Date.parse(e.startedAt) >= since) && (needle === "" || [e.what, outcomeLabel(e), e.detail ?? ""].some((text) => text.toLowerCase().includes(needle))))
}

const csvCell = (text: string) => `"${text.replaceAll('"', '""')}"`

/** The rows as CSV, one line per entry, headers first. */
export function entriesCsv(m: Messages, rows: Entry[]): string {
  const lines = [[m.activity_what(), m.activity_outcome(), m.activity_detail(), m.activity_when()], ...rows.map((e) => [e.what, outcomeLabel(e), e.detail ?? "", e.startedAt])]
  return `${lines.map((line) => line.map(csvCell).join(",")).join("\r\n")}\r\n`
}

function columns(m: Messages): Column<Entry>[] {
  return [
    { id: "what", header: m.activity_what(), rowHeader: true, truncate: true, sortValue: (e) => e.what, cell: (e) => e.what },
    { id: "outcome", header: m.activity_outcome(), sortValue: (e) => e.outcome ?? e.outcomeText ?? null, cell: (e) => (e.outcome ? <StatusBadge kind="operation" value={e.outcome} /> : e.outcomeText) },
    { id: "detail", header: m.activity_detail(), truncate: true, sortValue: (e) => e.detail ?? null, cell: (e) => e.detail ?? "–" },
    { id: "when", header: m.activity_when(), truncateMin: "date", sortValue: (e) => e.startedAt, cell: (e) => <DateText at={e.startedAt} /> },
    { id: "finished", header: m.status_finished(), truncateMin: "date", sortValue: (e) => e.finishedAt, cell: (e) => (e.finishedAt ? <DateText at={e.finishedAt} /> : "–") },
  ]
}

export function ActivityPage() {
  const m = useMessages()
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
  useRefreshOnEvent(SCAN_PROGRESS_EVENT, libraryKey("libraryListOperations"))
  useRefreshOnEvent(MEASUREMENT_PROGRESS_EVENT, libraryKey("pixListMeasurementRuns"))
  const reads = [scans, runs, adoptions, locations, feed, running, reminders]
  const failed = reads.find((read) => read.isError)
  const names = new Map((locations.data ?? []).map((l) => [l.location.id, l.location.name]))
  const rows = scans.data && runs.data && adoptions.data ? activityEntries(m, scans.data, runs.data, adoptions.data, names, feed.data, reminders.data?.deliveries) : []
  const [query, setQuery] = useState("")
  const [range, setRange] = useState<Range | "">("")
  const [page, setPage] = useState(0)
  const shown = useMemo(() => filterEntries(rows, query, range, Date.now()), [rows, query, range])
  const pages = Math.max(1, Math.ceil(shown.length / PAGE_ROWS))
  const at = Math.min(page, pages - 1)
  const first = at * PAGE_ROWS
  const pageRange = m.activity_page_range({ from: formatCount(Math.min(first + 1, shown.length)), to: formatCount(Math.min(first + PAGE_ROWS, shown.length)), total: formatCount(shown.length) })
  const full = [scans.data, runs.data, adoptions.data].some((list) => (list?.length ?? 0) >= ACTIVITY_PAGE)
  return (
    <ListPage
      title={m.nav_activity()}
      summary={m.activity_entry_count({ count: shown.length, n: formatCount(shown.length) })}
      notice={full ? { tone: "info", title: m.settings_gap_refusals_paged({ n: formatCount(ACTIVITY_PAGE) }) } : null}
      actions={[
        { id: "activity-export", label: m.activity_export(), run: () => library.activityExport("activity.csv", entriesCsv(m, shown)), unavailable: shown.length === 0 ? { action: m.activity_export(), reason: m.activity_empty_operations(), blockers: [] } : undefined },
        { id: "activity-previous", label: m.activity_previous(), run: () => setPage(at - 1), unavailable: at === 0 ? { action: m.activity_previous(), reason: pageRange, blockers: [] } : undefined },
        { id: "activity-next", label: m.activity_next(), run: () => setPage(at + 1), unavailable: at >= pages - 1 ? { action: m.activity_next(), reason: pageRange, blockers: [] } : undefined },
      ]}
      table={{
        label: m.activity_caption(),
        rows: shown.slice(first, first + PAGE_ROWS),
        columns: columns(m),
        getRowId: (e) => e.id,
        toolbar: {
          search: { label: m.activity_search(), value: query, onChange: (value) => { setQuery(value); setPage(0) } },
          facets: {
            items: [{ id: "range", label: m.activity_range(), kind: "single", value: range, options: [{ value: "day", label: m.activity_range_day() }, { value: "week", label: m.activity_range_week() }, { value: "month", label: m.activity_range_month() }] }],
            onChange: (patch) => { setRange(patch.range as Range | ""); setPage(0) },
          },
        },
        loading: !failed && rows.length === 0 && reads.some((read) => read.isPending),
        error: failed ? { message: readError(m, failed.error), onRetry: () => reads.forEach((read) => void read.refetch()) } : undefined,
        empty: m.activity_empty_operations(),
      }}
    />
  )
}
