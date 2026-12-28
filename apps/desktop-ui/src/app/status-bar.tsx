/**
 * The status bar (shell-owned; round 5 P-SB3, F7, D-W92, D-W144): the
 * library reads behind the window's bottom bar. The look lives in
 * `@/components/app/status-bar`.
 *
 * - Left: the locations online, from `libraryListLocations`, opening
 *   Settings › Locations; then the selection count a list reports with
 *   `useStatusSelection`.
 * - Middle: the scans running now, newest first, each opening Activity,
 *   with Cancel (`libraryCancelScan`). Two show from 1440 px, one below,
 *   the rest under "+N".
 * - Right: one counter per severity with issues, from `libraryIssues`
 *   (counts only). Each opens a menu of the pages its issues are on, each
 *   filtered to the affected rows, with its count; a counter none of whose
 *   pages is registered yet shows its count without a menu. There is no
 *   Issues hub, and Dismiss and Restore stay on the rows (issue-actions.ts).
 *
 * Every link appears once its page's route is registered (navigation.ts);
 * until then the item shows its words without a link. A failed read says so
 * in the bar, with Retry. The bar's polite live region reads each change
 * once: the counters changing, a scan finishing, a read failing; what the
 * window shows at start is not announced.
 *
 * `useStatusRefresh`, mounted once per window, keeps one refresher per
 * read: a settled scan refreshes issues and locations, and a scan that
 * starts or settles refreshes the running list. A write that changes issues
 * invalidates `libraryKey("libraryIssues")` itself.
 */
import { type QueryClient, useQuery, useQueryClient } from "@tanstack/react-query"
import { Bell, CircleCheck, HardDrive } from "lucide-react"
import { type RefObject, useEffect, useRef, useState } from "react"
import { useRefreshOnEvent } from "@/api/events"
import { type ActivityOperation, type IssuePage, type IssueSeverity, type IssueView, type Issue as LibraryIssue, type RunningWork as RunningJob, library, MEASUREMENT_PROGRESS_EVENT, SCAN_PROGRESS_EVENT, type ScanOperation, type ScanProgressEvent } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import type { StepLink } from "@/components/app/contracts"
import { toast } from "@/components/app/feedback"
import { markNotificationsRead, useNotificationHistory } from "@/components/app/notification-history"
import { ISSUE_SEVERITIES, SEVERITY } from "@/components/app/issue-copy"
import { failureMessage } from "@/components/app/run-result"
import {
  ListEmptyRow,
  ListNotice,
  ListOperationRow,
  ListPopover,
  ListRows,
  StatusBar as StatusBarFrame,
  StatusCounter,
  type StatusCounterPage,
  StatusGroup,
  StatusLink,
  StatusOperation,
  StatusSelection,
  StatusText,
} from "@/components/app/status-bar"
import { useSelectionContext } from "@/components/app/status-selection"
import { Button } from "@/components/ui/button"
import { formatCount, formatList, formatTime } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { NARROW_QUERY, useMediaQuery } from "@/lib/use-media-query"
import { cn } from "@/lib/utils"
import { jobId, workTitle } from "@/components/domain/running-work"
import { processState } from "@/features/library/calibration-process"
import { runningActivityQuery } from "@/features/settings/queries"
import { useRoutable } from "./navigation"
import { useMessages } from "./preferences"

/** Two running scans show inline from here; below it one. */
const WIDE = "(min-width: 1440px)"
/** The newest scans the bar reads; running ones are always among them. */
const RECENT_SCANS = 20

/** The status bar's library reads. */
/**
 * Locations and issues are read again every 30 s as well: the library's availability check (also every 30 s) marks
 * an ejected root Offline without a scan, so no event announces it (F-32, J38 S5).
 */
const AVAILABILITY_POLL_MS = 30_000
export const ISSUES_QUERY = { ...libraryQuery("libraryIssues"), refetchInterval: AVAILABILITY_POLL_MS }
const LOCATIONS_QUERY = { ...libraryQuery("libraryListLocations"), refetchInterval: AVAILABILITY_POLL_MS }
const SCANS_QUERY = libraryQuery("libraryListOperations", null, 0, RECENT_SCANS)
/** Home's dashboard: its `runningWork` lists every running job (measurement, Apply and other Project steps, import, storage), which the two reads above do not (F-34). Read again on each event that changes work, and while any runs; idle, only slowly, since no event announces a job that starts. */
const JOBS_QUERY = libraryQuery("homeDashboard", {})
const JOBS_RUNNING_MS = 2000
const JOBS_IDLE_MS = 10000
/** The running jobs the bar names beyond the scans and archives it already shows: scans come from the scan list, archives and transfers from the activity read, so neither is counted twice. */
export function otherJobs(work: readonly RunningJob[], archives: readonly ActivityOperation[]): RunningJob[] {
  const listed = new Set(archives.map((op) => op.id))
  return work.filter((w) => w.kind !== "scan" && !listed.has(jobId(w)))
}
const isArchive = (op: ActivityOperation) => op.status === "running" && (op.kind === "project_archive" || op.kind === "transfer" || op.kind === "duplicate_scan")

/** The Issues facet value each owning page filters its rows by (issue-actions.ts). */
const WITH_ISSUES = { issues: "with-issues" }

/** The page an issue's action opens, filtered to the rows it is on. */
export function issuePageLink(page: IssuePage): StepLink {
  switch (page.kind) {
    case "sessions":
      return { to: "/sessions", search: WITH_ISSUES }
    case "locations":
      return { to: "/settings/locations", search: WITH_ISSUES }
    case "activity":
      return { to: "/activity", search: WITH_ISSUES }
    case "project":
      return { to: "/projects/$projectId", params: { projectId: page.id }, search: WITH_ISSUES }
  }
}

function samePage(a: IssuePage, b: IssuePage): boolean {
  return a.kind === b.kind && (a.kind !== "project" || (b.kind === "project" && a.id === b.id))
}

/** The words of an issue page: its area, or the Project its issues name. */
function pageName(m: Messages, page: IssuePage, issues: readonly LibraryIssue[]): string {
  switch (page.kind) {
    case "sessions":
      return m.nav_sessions()
    case "locations":
      return m.common_locations()
    case "activity":
      return m.nav_activity()
    case "project":
      return issues.find((issue) => samePage(issue.page, page))?.name ?? m.nav_projects()
  }
}

/** How many rows hold an issue on the Sessions page and on Projects' pages, every severity together: the rows the status-bar counters count, each once. */
export function issueBadgeCounts(view: IssueView | undefined): { sessions: number; projects: number } {
  const pages = view?.pageRows ?? []
  const sum = (kind: "sessions" | "project") => pages.filter((entry) => entry.page.kind === kind).reduce((total, entry) => total + entry.rows, 0)
  return { sessions: sum("sessions"), projects: sum("project") }
}

/** A counter's words: "2 errors", "1 warning", "3 info". */
function counterLabel(m: Messages, severity: IssueSeverity, count: number): string {
  if (severity === "danger") return m.status_bar_errors({ count })
  if (severity === "warning") return m.status_bar_warnings({ count })
  return m.status_bar_info({ count })
}

/** All the counters in words, "1 error and 2 warnings", or "No issues". */
export function issuesWords(m: Messages, counts: IssueView["counts"]): string {
  const counters = ISSUE_SEVERITIES.filter((severity) => counts[severity] > 0).map((severity) => counterLabel(m, severity, counts[severity]))
  return counters.length > 0 ? formatList(counters) : m.issues_none()
}

/** The Sessions filter a library count opens; the other issues on Sessions are per-session rows, opened by the Issues facet. */
const SESSION_FILTERS: Partial<Record<LibraryIssue["kind"], { filter: "needs-target" | "not-in-project" | "needs-calibration" | "duplicates"; label: (m: Messages) => string }>> = {
  "needs-target": { filter: "needs-target", label: (m) => m.sessions_filter_needs_target() },
  "not-in-project": { filter: "not-in-project", label: (m) => m.sessions_filter_not_in_project() },
  "needs-calibration": { filter: "needs-calibration", label: (m) => m.sessions_filter_needs_calibration() },
  // The Duplicates issue is the library's, on no session: it opens the Sessions that hold extra copies, not an issues list that would be empty.
  // Its count is copies, not sessions, so its entry says "extra copies" (the filter lists the sessions that hold them).
  duplicates: { filter: "duplicates", label: (m) => m.sessions_filter_duplicates() },
}

/** One severity's Sessions issues, one entry per filter its library counts name, the rest under the Issues facet (J37 S1, J38 S2). */
function sessionPages(m: Messages, view: IssueView, severity: IssueSeverity, rows: number): StatusCounterPage[] {
  const groups = new Map<string, { link: StepLink; count: number; filter?: string }>()
  for (const issue of view.issues) {
    if (issue.severity !== severity || issue.page.kind !== "sessions") continue
    const named = issue.owner.kind === "library" ? SESSION_FILTERS[issue.kind] : undefined
    const key = named?.filter ?? "with-issues"
    const group = groups.get(key) ?? { link: named ? { to: "/sessions", search: { filter: named.filter } } : { to: "/sessions", search: { ...WITH_ISSUES, severity } }, count: 0, filter: named?.label(m) }
    group.count += named ? issue.count : 1
    groups.set(key, group)
  }
  const lone = groups.size === 1
  // J38 S2: several kinds share Sessions, so the menu also offers every affected row at once, counting each session once however many issues it has.
  const combined: StatusCounterPage[] = lone || groups.size === 0 ? [] : [{ id: `${severity}:sessions:all`, link: { to: "/sessions", search: { ...WITH_ISSUES, severity, library: "1" } }, label: m.status_bar_issue_page({ page: m.nav_sessions(), count: formatCount(rows) }) }]
  return [...combined, ...[...groups].map(([key, group]) => ({
    id: `${severity}:sessions:${key}`,
    link: group.link,
    label: m.status_bar_issue_page({ page: lone || !group.filter ? m.nav_sessions() : m.status_bar_page_in({ area: m.nav_sessions(), page: group.filter }), count: key === "duplicates" ? m.status_bar_extra_copies({ count: group.count, n: formatCount(group.count) }) : formatCount(group.count) }),
  }))]
}

/** The pages one severity's issues are on, in the library's order, each with its count; a page whose route is not registered yet is left out. */
export function counterPages(m: Messages, view: IssueView, severity: IssueSeverity, routable: (to: string) => boolean, toStack = 0): StatusCounterPage[] {
  // J19 S7a: the calibration processes waiting to stack are info, and open the Raw sets filtered to them.
  const calibration: StatusCounterPage[] = severity === "info" && toStack > 0 ? [{ id: "info:calibration", link: { to: "/calibration", search: { view: "raws", filter: "to-stack" } }, label: m.status_bar_issue_page({ page: m.nav_calibration(), count: formatCount(toStack) }) }] : []
  return [
    ...calibration,
    ...view.pages
    .filter((page) => page.severity === severity)
    .flatMap((page) =>
      page.page.kind === "sessions"
        ? sessionPages(m, view, severity, page.rows)
        : [{ id: `${severity}:${JSON.stringify(page.page)}`, link: issuePageLink(page.page), label: m.status_bar_issue_page({ page: pageName(m, page.page, view.issues), count: formatCount(page.count) }) }],
    )
  ].filter(({ link }) => routable(link.to))
}

function settled(event: ScanProgressEvent): boolean {
  return event.state !== "running"
}

/** Whether the last running-list read already lists `operationId` as running. */
function listedRunning(client: QueryClient, operationId: string): boolean {
  return (client.getQueryData(SCANS_QUERY.queryKey) ?? []).some((scan) => scan.id === operationId && scan.state === "running")
}

/** One refresher per status read, for the window's lifetime (see the module comment). */
export function useStatusRefresh(): void {
  const client = useQueryClient()
  // A settled scan, new captures and a saved Activity row refresh every library read in `useRefreshOnLibraryChange` (api/changes.ts).
  // Measurement progress is not a library change event, so the dashboard counts keep their own refresher.
  useRefreshOnEvent(MEASUREMENT_PROGRESS_EVENT, libraryKey("homeDashboard"))
  // A scan that starts or settles changes the list; progress within a listed scan does not.
  useRefreshOnEvent(SCAN_PROGRESS_EVENT, libraryKey("libraryListOperations"), (event) => settled(event) || !listedRunning(client, event.operationId))
}

/** A read that failed: what failed, then Retry. */
function FailedRead({ text, onRetry, ...data }: { text: string; onRetry: () => void } & { [key: `data-${string}`]: string }) {
  const m = useMessages()
  return (
    <StatusGroup label={text} {...data}>
      <StatusText>
        <SEVERITY.danger.icon aria-hidden="true" className={cn("mr-1 inline size-3", SEVERITY.danger.text)} />
        {text}
      </StatusText>
      <Button variant="ghost" size="xs" aria-label={`${m.verb_retry()}: ${text}`} onClick={onRetry}>
        {m.verb_retry()}
      </Button>
    </StatusGroup>
  )
}

// ---------------------------------------------------------------------------
// Left: locations and the selection
// ---------------------------------------------------------------------------

function LocationsItem({ narrow }: { narrow: boolean }) {
  const m = useMessages()
  const routable = useRoutable()
  const read = useQuery(LOCATIONS_QUERY)
  if (read.isPending) return null
  if (read.isError) return <FailedRead text={m.status_bar_locations_failed()} onRetry={() => void read.refetch()} data-status-locations="failed" />
  const live = read.data.filter(({ location }) => location.lifecycle === "active")
  const online = live.filter(({ location }) => location.availability === "available").length
  const text = live.length === 0 ? m.storage_no_locations() : m.status_bar_locations_online({ online, total: live.length })
  if (routable("/settings/locations")) return <StatusLink to="/settings/locations" icon={HardDrive} label={m.common_locations()} text={text} compact={narrow} data-status-locations="" />
  return <StatusText data-status-locations="">{`${m.common_locations()}: ${text}`}</StatusText>
}

function SelectionItem() {
  const m = useMessages()
  const selection = useSelectionContext()
  if (!selection) return null
  return <StatusSelection>{selection.total !== null ? m.status_bar_selected_of({ count: selection.count, total: selection.total }) : m.status_bar_selected({ count: selection.count })}</StatusSelection>
}

// ---------------------------------------------------------------------------
// Middle: running scans
// ---------------------------------------------------------------------------

/** A cancelled scan settles through its next event; a refused Cancel says why. */
async function cancelScan(m: Messages, scan: ScanOperation): Promise<void> {
  const result = await library.libraryCancelScan(scan.id)
  if (!result.ok) toast({ message: failureMessage(m, result.failure) })
}

function ScanItem({ scan, name, expanded = false, onCancel }: { scan: ScanOperation; name: string; expanded?: boolean; onCancel: () => void }) {
  const m = useMessages()
  // A scan discovers its size as it goes: it pulses, with no percentage.
  return <StatusOperation id={scan.id} title={m.op_index_title_one({ name })} href="/activity" value={null} word="" expanded={expanded} onCancel={onCancel} />
}

/** Running scans, newest first: `inline` in the bar, the rest under "+N". */
function RunningScans({ running, inline, nameOf, group }: { running: ScanOperation[]; inline: ScanOperation[]; nameOf: (scan: ScanOperation) => string; group: RefObject<HTMLDivElement | null> }) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const rows = useRef<HTMLUListElement>(null)
  const rest = running.length - inline.length
  // Focus moves before the cancelled item unmounts (WCAG 2.4.3): to the next scan in its list, else to the bell.
  const cancel = (scan: ScanOperation, listed: boolean) => {
    const listGoes = listed && rest <= 1
    const scans = listGoes ? [] : listed ? running : inline
    const next = scans[scans.indexOf(scan) + 1]
    const scope = listed ? rows.current : group.current
    const footer = group.current?.closest("footer")
    const target = (next ? scope?.querySelector<HTMLElement>(`[data-operation="${next.id}"] a`) : null) ?? footer?.querySelector<HTMLElement>("[data-status-bell]")
    target?.focus()
    if (listGoes) setOpen(false)
    void cancelScan(m, scan)
  }
  return (
    <StatusGroup ref={group} label={m.status_running()} layout="work" data-status-work="">
      {inline.map((scan) => (
        <ScanItem key={scan.id} scan={scan} name={nameOf(scan)} onCancel={() => cancel(scan, false)} />
      ))}
      {rest > 0 ? (
        <ListPopover open={open} onOpenChange={setOpen} align="center" width="sm" label={m.status_running()} trigger={{ label: m.status_bar_more_running({ count: rest }), content: `+${rest}`, "data-status-more": "work" }}>
          <ListRows ref={rows} dense>
            {running.map((scan) => (
              <ListOperationRow key={scan.id}>
                <ScanItem scan={scan} name={nameOf(scan)} expanded onCancel={() => cancel(scan, true)} />
              </ListOperationRow>
            ))}
          </ListRows>
        </ListPopover>
      ) : null}
    </StatusGroup>
  )
}

/** One running archive: its name and a pulse, opening Activity; it has no Cancel (Stop belongs to Close). */
function ArchiveItem({ op, expanded = false }: { op: ActivityOperation; expanded?: boolean }) {
  const m = useMessages()
  const title = op.kind === "transfer" ? m.activity_transfer() : op.kind === "duplicate_scan" ? m.storage_scan() : m.op_archive_title({ name: op.subject?.label ?? "–" })
  return <StatusOperation id={op.id} title={title} href="/activity" value={null} word="" expanded={expanded} />
}

/** One other running job (measurement, Apply, import, storage): its name and a pulse, opening Activity. */
function JobItem({ job }: { job: RunningJob }) {
  const m = useMessages()
  return <StatusOperation id={jobId(job)} title={workTitle(m, job)} href="/activity" value={null} word="" />
}

/** The running scans; shown once Activity, where each opens, is registered. */
export function RunningWork({
  running,
  archives,
  jobs,
  nameOf,
  wide,
  failed,
  onRetry,
  archivesFailed,
  onRetryArchives,
}: {
  running: ScanOperation[]
  archives: ActivityOperation[]
  jobs: RunningJob[]
  nameOf: (scan: ScanOperation) => string
  wide: boolean
  failed: boolean
  onRetry: () => void
  archivesFailed: boolean
  onRetryArchives: () => void
}) {
  const m = useMessages()
  const group = useRef<HTMLDivElement>(null)
  if (failed || archivesFailed) {
    // A failed read shows no archive: its state is unknown, and each read retries on its own.
    return (
      <FailedRead
        text={m.status_bar_scans_failed()}
        onRetry={() => {
          if (failed) onRetry()
          if (archivesFailed) onRetryArchives()
        }}
        data-status-work="failed"
      />
    )
  }
  if (running.length === 0 && archives.length === 0 && jobs.length === 0) return <StatusText data-status-idle="">{m.status_bar_idle()}</StatusText>
  const shown = archives.slice(0, wide ? 2 : 1)
  const shownJobs = jobs.slice(0, wide ? 2 : 1)
  return (
    <>
      {running.length > 0 ? <RunningScans running={running} inline={running.slice(0, wide ? 2 : 1)} nameOf={nameOf} group={group} /> : null}
      {archives.length > 0 ? (
        <StatusGroup label={m.status_running()} layout="work" data-status-work="archive">
          {shown.map((op) => (
            <ArchiveItem key={op.id} op={op} />
          ))}
          {archives.length > shown.length ? <StatusText>{`+${archives.length - shown.length}`}</StatusText> : null}
        </StatusGroup>
      ) : null}
      {jobs.length > 0 ? (
        <StatusGroup label={m.status_running()} layout="work" data-status-work="jobs">
          {shownJobs.map((job) => (
            <JobItem key={jobId(job)} job={job} />
          ))}
          {jobs.length > shownJobs.length ? <StatusText>{`+${jobs.length - shownJobs.length}`}</StatusText> : null}
        </StatusGroup>
      ) : null}
    </>
  )
}

// ---------------------------------------------------------------------------
// Right: the issue counters
// ---------------------------------------------------------------------------

/** A counter whose pages are not registered yet: its count, with no menu. */
function CountOnly({ label, severity, count }: { label: string; severity: IssueSeverity; count: number }) {
  const Icon = SEVERITY[severity].icon
  return (
    <StatusText data-status-counter={severity} data-count={count}>
      <Icon role="img" aria-label={label} className={cn("mr-1 inline size-3", SEVERITY[severity].text)} />
      <span aria-hidden="true">{count}</span>
    </StatusText>
  )
}

/** The calibration processes waiting to stack (J19 S7a): each counts once, as info, in the counters and in the words that read them (F-35). */
function useToStack(): number {
  const processes = useQuery(libraryQuery("calibrationProcesses"))
  return (processes.data ?? []).filter((p) => processState(p) === "to_stack").length
}

/** The counters as shown: the library's counts plus the processes to stack. */
export function shownCounts(counts: IssueView["counts"], toStack: number): IssueView["counts"] {
  return { ...counts, info: counts.info + toStack }
}

function IssueCounters() {
  const m = useMessages()
  const routable = useRoutable()
  const read = useQuery(ISSUES_QUERY)
  const toStack = useToStack()
  if (read.isPending) return null
  if (read.isError) return <FailedRead text={m.status_bar_issues_failed()} onRetry={() => void read.refetch()} data-status-issues="failed" />
  const view = read.data
  // J19 S7a: each calibration process waiting to stack counts once, as info.
  const counts = shownCounts(view.counts, toStack)
  const total = counts.danger + counts.warning + counts.info
  return (
    <StatusGroup label={m.issues_title()} data-status-issues={total === 0 ? "none" : total}>
      {total === 0 ? (
        <StatusText>
          <CircleCheck role="img" aria-label={m.issues_none()} className="size-3" />
        </StatusText>
      ) : (
        ISSUE_SEVERITIES.map((severity) => {
          const count = counts[severity]
          if (count === 0) return null
          const label = counterLabel(m, severity, count)
          const pages = counterPages(m, view, severity, routable, toStack)
          if (pages.length === 0) return <CountOnly key={severity} label={label} severity={severity} count={count} />
          return <StatusCounter key={severity} label={label} icon={SEVERITY[severity].icon} tone={severity} count={count} pages={pages} data-status-counter={severity} data-count={count} />
        })
      )}
    </StatusGroup>
  )
}

/** The bell: the unread count, opening the notification history; opening it marks all seen. */
export function NotificationBell() {
  const m = useMessages()
  const { entries, unread } = useNotificationHistory()
  const [open, setOpen] = useState(false)
  const label = unread > 0 ? `${m.status_bar_notifications()}: ${m.status_bar_unread({ count: unread })}` : m.status_bar_notifications()
  return (
    <ListPopover
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) markNotificationsRead()
      }}
      width="lg"
      title={m.status_bar_notifications()}
      link={{ label: m.nav_activity(), to: "/activity" }}
      trigger={{ label, icon: Bell, content: unread > 0 ? unread : undefined, "data-status-bell": unread }}
    >
      <ListRows>
        {entries.length === 0 ? (
          <ListEmptyRow>{m.status_bar_no_notifications()}</ListEmptyRow>
        ) : (
          entries.map((entry) => <ListNotice key={entry.id} id={String(entry.id)} tone="neutral" text={entry.message} full={entry.message} href={entry.href} onNavigate={() => setOpen(false)} at={entry.at} time={formatTime(entry.at)} />)
        )}
      </ListRows>
    </ListPopover>
  )
}

// ---------------------------------------------------------------------------
// The live region
// ---------------------------------------------------------------------------

interface StatusSnapshot {
  /** The counters in words; null until the first read answers or while it fails. */
  issues: string | null
  failures: string[]
  /** Running scan id to its location's name; null while the list is unread. */
  running: Map<string, string> | null
}

/** What changed between two snapshots, in words; a failure is news even at start, the first counts are not. */
function statusNews(m: Messages, before: StatusSnapshot, now: StatusSnapshot): string[] {
  const news: string[] = []
  if (now.issues !== null && before.issues !== null && now.issues !== before.issues) news.push(now.issues)
  if (now.issues !== null && before.issues === null && before.failures.includes(m.status_bar_issues_failed())) news.push(now.issues)
  news.push(...now.failures.filter((failure) => !before.failures.includes(failure)))
  if (before.running && now.running) {
    for (const [id, name] of before.running) if (!now.running.has(id)) news.push(m.status_bar_scan_finished({ name }))
  }
  return news
}

/** The words the bar's live region reads: set only when something changes, so one change is read once. */
function useStatusAnnouncement(snapshot: StatusSnapshot): string {
  const m = useMessages()
  const previous = useRef<StatusSnapshot | null>(null)
  const [announcement, setAnnouncement] = useState("")
  const key = JSON.stringify([snapshot.issues, snapshot.failures, snapshot.running ? [...snapshot.running] : null])
  useEffect(() => {
    const before = previous.current
    previous.current = snapshot
    if (!before) return
    const news = statusNews(m, before, snapshot)
    if (news.length > 0) setAnnouncement(news.join(". "))
  }, [key]) // `key` is the snapshot's words: the effect runs once per change.
  return announcement
}

// ---------------------------------------------------------------------------
// The bar
// ---------------------------------------------------------------------------

export function StatusBar() {
  const m = useMessages()
  const routable = useRoutable()
  const narrow = useMediaQuery(NARROW_QUERY)
  const wide = useMediaQuery(WIDE)
  const issues = useQuery(ISSUES_QUERY)
  const toStack = useToStack()
  const setup = useQuery(libraryQuery("librarySetupState"))
  const locations = useQuery(LOCATIONS_QUERY)
  // Running work opens Activity: until that page is registered the bar neither reads nor announces it.
  const activity = routable("/activity")
  const scans = useQuery({ ...SCANS_QUERY, enabled: activity })
  const feed = useQuery({ ...runningActivityQuery(), enabled: activity })
  const running = activity ? (scans.data ?? []).filter((scan) => scan.state === "running") : []
  const archives = activity ? (feed.data ?? []).filter(isArchive) : []
  const dashboard = useQuery({ ...JOBS_QUERY, enabled: activity && setup.data === "finished", refetchInterval: (query) => ((query.state.data?.runningWork.length ?? 0) > 0 ? JOBS_RUNNING_MS : JOBS_IDLE_MS) })
  const jobs = activity ? otherJobs(dashboard.data?.runningWork ?? [], archives) : []
  const names = new Map((locations.data ?? []).map(({ location }) => [location.id, location.name]))
  const nameOf = (scan: ScanOperation) => names.get(scan.locationId) ?? m.common_locations()
  const announcement = useStatusAnnouncement({
    issues: issues.data ? issuesWords(m, shownCounts(issues.data.counts, toStack)) : null,
    failures: [
      ...(issues.isError ? [m.status_bar_issues_failed()] : []),
      ...(locations.isError ? [m.status_bar_locations_failed()] : []),
      ...(activity && (scans.isError || feed.isError) ? [m.status_bar_scans_failed()] : []),
    ],
    running: activity && scans.data ? new Map(running.map((scan) => [scan.id, nameOf(scan)])) : null,
  })
  return (
    <StatusBarFrame
      label={m.status_bar()}
      landmark
      announcement={announcement}
      start={
        <>
          <LocationsItem narrow={narrow} />
          <SelectionItem />
        </>
      }
      middle={activity ? <RunningWork running={running} archives={archives} jobs={jobs} nameOf={nameOf} wide={wide} failed={scans.isError} onRetry={() => void scans.refetch()} archivesFailed={feed.isError} onRetryArchives={() => void feed.refetch()} /> : <StatusText data-status-idle="">{m.status_bar_idle()}</StatusText>}
      end={
        <>
          <IssueCounters />
          <NotificationBell />
        </>
      }
    />
  )
}
