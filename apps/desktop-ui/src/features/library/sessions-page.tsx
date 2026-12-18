/**
 * S11 Sessions (LIB-FR-16 to LIB-FR-18): the Library's light sessions,
 * newest night first, as `library_list_sessions` lists them. The Status
 * facet picks one of the library's own filters (Needs a Target, Not in any
 * Project, Needs calibration, Duplicates, Trashed), each counted by
 * `library_session_filter_counts` where the library counts it; the search
 * narrows the rows read. `?filter=` and `?issues=with-issues` (the
 * status-bar counters' link) set them from a link.
 *
 * The empty state (W5, astro-plan-ceg4g): an empty library offers Import…
 * in place; with rows hidden by a filter or the search, it names what hides
 * them and adds no second reset, since the chip row already offers Clear.
 * The page has no Import button of its own: the window toolbar's Import…
 * is the one.
 *
 * A row click or the row's Details docks the session's detail beside the
 * list (`?open=`, session-dock.tsx; 063 FR-028, J04 S4); the page stays.
 */
import { useNavigate, useSearch } from "@tanstack/react-router"
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { Layers } from "lucide-react"
import type { ArchiveProgress, LibraryCleanupReport, SessionSummary, TrashedAsset_Serialize } from "@/api/ipc"
import type { IssueKind } from "@/components/app/issue-copy"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Column, Facet } from "@/components/app/contracts"
import { EmptyState } from "@/components/app/feedback"
import { useFollowLink } from "@/components/app/links"
import { StatusBadge } from "@/components/app/status"
import { type IssueFilter, issuesFacet, matchesIssueFilter, parseIssueFilter, withIssueItems } from "@/components/app/issue-actions"
import { issueCopy } from "@/components/app/issue-copy"
import { useRowIssues } from "@/app/row-issues"
import { ListPage } from "@/components/templates/list-page"
import { formatCount, formatDateTime, formatExposure, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { AddSessionsToProjectDialog, AddToProjectDialog, type NewProjectSheet } from "./add-to-project"
import { readError } from "./parts"
import { useReviewQueue } from "./review-queue"
import { LibraryCleanupDialog, useCleanupReport } from "./library-cleanup"
import { ArchiveSessionsDialog, useArchiveReport } from "./sessions-archive"
import { pendingSessionIds } from "./pending-work"
import { allSessionsQuery, dashboardQuery, filterCountsQuery, lastScanQuery, locationsQuery, SESSION_PAGE, type SessionFilter, sessionQuery, sessionsQuery, trashedAssetsQuery } from "./queries"
import { keyParts, sessionLabel } from "@/components/domain/session-label"
import { useSessionDetail } from "./session-dock"
import { DuplicatesBadge } from "@/components/domain/duplicates-badge"

/** The Status facet's values, as `?filter=` carries them. */
const FILTERS = { "needs-target": "needs_target", "not-in-project": "not_in_any_project", "needs-calibration": "needs_calibration", duplicates: "duplicates", trashed: "trashed" } as const satisfies Record<string, SessionFilter>
/** Needs review is the queue the library's per-session admission builds (review-queue.ts); the other filters are the library's own. */
type FilterParam = keyof typeof FILTERS | "needs-review" | "all"

function filterOf(value: string | undefined): FilterParam {
  return value === "needs-review" || (value !== undefined && Object.hasOwn(FILTERS, value)) ? (value as FilterParam) : "all"
}

function filterLabel(m: Messages, filter: FilterParam): string {
  switch (filter) {
    case "all":
      return m.sessions_filter_all()
    case "needs-review":
      return m.status_needs_review()
    case "needs-target":
      return m.sessions_filter_needs_target()
    case "not-in-project":
      return m.sessions_filter_not_in_project()
    case "needs-calibration":
      return m.sessions_filter_needs_calibration()
    case "duplicates":
      return m.sessions_filter_duplicates()
    case "trashed":
      return m.status_trashed()
  }
}

function emptyTitle(m: Messages, filter: FilterParam): string {
  switch (filter) {
    case "all":
      return m.sessions_empty_all()
    case "needs-review":
      return m.sessions_empty_needs_review()
    case "needs-target":
      return m.sessions_empty_needs_target()
    case "not-in-project":
      return m.sessions_empty_not_in_project()
    case "needs-calibration":
      return m.sessions_empty_needs_calibration()
    case "duplicates":
      return m.sessions_empty_duplicates()
    case "trashed":
      return m.sessions_empty_trashed()
  }
}

type Search = { filter?: string; issues?: string; severity?: string; library?: string; q?: string; group?: string; pending?: string; open?: string }

export function SessionsPage({ newProject }: { newProject: NewProjectSheet }) {
  const m = useMessages()
  const follow = useFollowLink()
  const navigate = useNavigate()
  const search = useSearch({ strict: false }) as Search
  const filter = filterOf(search.filter)
  const issueFilter: IssueFilter | "" = parseIssueFilter(search.issues)
  const withIssues = issueFilter !== ""
  const query = search.q ?? ""
  const [selected, setSelected] = useState<string[]>([])
  const [archiving, setArchiving] = useState<string[] | null>(null)
  const [adding, setAdding] = useState<string[] | null>(null)
  // Add to Project names each session's Target, so the selected sessions are read once for it.
  const addReads = useQueries({ queries: (adding ?? []).map((id) => sessionQuery(id)) })
  const addFailed = addReads.find((r) => r.error)
  const addUnread = addFailed ? readError(m, addFailed.error) : addReads.some((r) => r.isPending) ? m.home_reading() : undefined
  // The row's session is read from the list while the dialog is open, so a refresh after a refused add shows the row as it is now.
  const [addingOne, setAddingOne] = useState<{ id: string; name: string } | null>(null)
  const [report, setReport] = useState<ArchiveProgress | null>(null)
  const reportNotice = useArchiveReport(report, () => setReport(null))
  const [cleaning, setCleaning] = useState(false)
  const [cleanup, setCleanup] = useState<LibraryCleanupReport | null>(null)
  const cleanupNotice = useCleanupReport(cleanup, () => setCleanup(null))
  // The latest report shows first; closing it shows the other.
  const [latest, setLatest] = useState<"archive" | "cleanup">("archive")
  // `?group=night` shows the same rows under one header per observing night; sessions and counts do not change (J19 S8).
  const byNight = search.group === "night"
  const sessionFilter = filter === "all" || filter === "needs-review" ? null : FILTERS[filter]
  const pending = String(search.pending) === "1"
  // Trashed lists frames (LIB-FR-18), not sessions: the sessions read is left off there.
  // Pending work counts every session, and the Duplicates facet counts the whole library (LIB-FR-22), so those lists read every page, not the first 500.
  const everySession = pending || filter === "duplicates"
  const sessions = useQuery({ ...(everySession ? allSessionsQuery(sessionFilter) : sessionsQuery(sessionFilter)), enabled: filter !== "trashed" })
  const trashed = useQuery({ ...trashedAssetsQuery(), enabled: filter === "trashed" })
  const queue = useReviewQueue(useQueryClient(), filter === "needs-review")
  const counts = useQuery(filterCountsQuery())
  const issues = useRowIssues()
  // Row membership in the library's three counts: the same filtered reads the Status facet lists. Pending work counts every session, so its membership reads every page too.
  const memberQuery = (f: SessionFilter) => (pending ? allSessionsQuery(f) : sessionsQuery(f))
  const members = [
    ["needs-target", useQuery(memberQuery("needs_target")).data],
    ["not-in-project", useQuery(memberQuery("not_in_any_project")).data],
    ["needs-calibration", useQuery(memberQuery("needs_calibration")).data],
  ] as const
  const memberOf = (s: SessionSummary): IssueKind[] => members.filter(([, rows]) => rows?.some((r) => r.session.id === s.session.id)).map(([kind]) => kind)
  const issuesOf = (s: SessionSummary) => issues.ofSession(s.session.id, memberOf(s))
  const addTo = (s: SessionSummary) => setAddingOne({ id: s.session.id, name: sessionLabel(m, s.session) })
  const issueRun = (s: SessionSummary, kind: IssueKind) => {
    const to = "/sessions/$sessionId"
    const params = { sessionId: s.session.id }
    if (kind === "not-in-project") return () => addTo(s)
    if (kind === "needs-target") return () => follow({ to, params, search: { step: "target" } })
    if (kind === "drift") return () => follow({ to, params, search: { step: "review" } })
    return () => follow({ to, params })
  }
  const locations = useQuery(locationsQuery())
  // The scan scope: every active Captures location, read for its last scan, so a scan that has returned no rows yet still marks the total.
  const captureLocations = (locations.data ?? []).map((state) => state.location).filter((l) => l.role === "captures" && l.lifecycle === "active")
  const scans = useQueries({ queries: captureLocations.map((l) => lastScanQuery(l.id)) })
  const scanning = scans.some((q) => q.data?.[0]?.state === "running")
  // `?pending=1`: exactly the sessions Home's Pending work counts (same function).
  const dashboard = useQuery({ ...dashboardQuery(), enabled: pending })
  const calibration = useQuery({ ...allSessionsQuery("needs_calibration"), enabled: pending && (dashboard.data?.topLine.needsCalibration ?? 0) > 0 })
  // The needs-calibration members share this read's key, so it can hold data while Home counts none: only a count above zero reads it.
  const pendingIds = pending && dashboard.data && (dashboard.data.topLine.needsCalibration === 0 || calibration.data) ? pendingSessionIds(dashboard.data, dashboard.data.topLine.needsCalibration > 0 ? (calibration.data ?? []) : []) : null
  const failed = [sessions, ...(pending ? [dashboard, calibration] : [])].find((q) => q.error)
  const setParams = (patch: Partial<Search>) =>
    void navigate({ to: "/sessions", search: (prev: Search) => Object.fromEntries(Object.entries({ ...prev, ...patch }).filter(([, v]) => v !== undefined && v !== "")), replace: true })

  // `?severity=` keeps only that severity's issues. Without `?library=1` it reads the issues a session owns; with it, the library's own counts the session is a member of count too (J38 S2).
  const severity = search.severity
  const ownOnly = severity !== undefined && search.library === undefined
  const matchesIssues = (s: SessionSummary) =>
    issueFilter === "with-issues" && severity !== undefined
      ? (ownOnly ? issues.of({ kind: "session", id: s.session.id }) : issuesOf(s)).live.some((issue) => issue.severity === severity)
      : matchesIssueFilter(issuesOf(s), issueFilter)
  const needle = query.trim().toLowerCase()
  const rows = (filter === "needs-review" ? queue.sessions : (sessions.data ?? [])).filter((s) => (filter !== "needs-review" || queue.ids.includes(s.session.id)) && (!pending || pendingIds?.has(s.session.id)) && matchesIssues(s) && (needle === "" || sessionLabel(m, s.session).toLowerCase().includes(needle) || s.session.key.toLowerCase().includes(needle)))
  const count = (f: FilterParam): number | undefined => {
    const c = counts.data
    if (f === "needs-review") return filter === "needs-review" && !queue.pending && !queue.error ? queue.ids.length : undefined
    if (!c) return undefined
    return f === "needs-target" ? c.needsTarget : f === "not-in-project" ? c.notInAnyProject : f === "needs-calibration" ? c.needsCalibration : f === "duplicates" ? c.duplicates : undefined
  }
  const facets: Facet[] = [
    {
      id: "filter",
      label: m.sessions_facet_status(),
      kind: "single",
      value: filter === "all" ? "" : filter,
      options: (["needs-review", "needs-target", "not-in-project", "needs-calibration", "duplicates", "trashed"] as const).map((f) => ({ value: f, label: filterLabel(m, f), count: count(f) })),
    },
    issuesFacet(m, (sessions.data ?? []).map(issuesOf), issueFilter),
  ]
  const locationNames = new Map((locations.data ?? []).map((l) => [l.location.id, l.location.name]))
  const namesOf = (s: SessionSummary) => s.locationIds.flatMap((id) => locationNames.get(id) ?? [])
  const night = (s: SessionSummary) => keyParts(s.session.key).night
  const columns: Column<SessionSummary>[] = [
    { id: "session", header: m.session_label(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (s) => sessionLabel(m, s.session), cell: (s) => sessionLabel(m, s.session) },
    { id: "night", header: m.session_observing_night(), sortValue: night, cell: (s) => (night(s) ? formatNight(night(s)!, true) : "–") },
    { id: "filter", header: m.run_field_filter(), sortValue: (s) => keyParts(s.session.key).filter, cell: (s) => keyParts(s.session.key).filter ?? "–" },
    { id: "exposure", header: m.run_field_exposure(), align: "right", sortValue: (s) => keyParts(s.session.key).exposure, cell: (s) => (keyParts(s.session.key).exposure !== null ? formatExposure(keyParts(s.session.key).exposure!) : "–") },
    { id: "frames", header: m.sessions_column_frames(), align: "right", sortValue: (s) => s.captureCount, cell: (s) => formatCount(s.captureCount) },
    { id: "duplicates", header: m.sessions_column_duplicates(), align: "right", sortValue: (s) => s.duplicates?.copies ?? 0, cell: (s) => <DuplicatesBadge summary={s} /> },
    { id: "location", header: m.home_column_location(), truncate: true, sortValue: (s) => namesOf(s).join(", "), cell: (s) => namesOf(s).join(", ") || "–" },
    {
      id: "availability",
      header: m.session_column_availability(),
      sortValue: (s) => s.availability,
      // Offline is not absence: the session stays listed, read as its last observation.
      cell: (s) => <StatusBadge kind="availability" value={s.availability === "available" ? "online" : s.availability === "retired" ? "retired" : s.availability === "missing" ? "absent" : s.availability === "offline" ? "offline" : "unreadable"} />,
    },
    {
      id: "issues",
      header: m.issues_title(),
      sortValue: (s) => issuesOf(s).live.length,
      // Each issue on its row with its own action button; a dismissed one reads as dismissed.
      cell: (s) => {
        const own = issuesOf(s)
        return (
          <span>
            {own.live.map((issue) => (
              <span key={issue.id}>
                {issueCopy(m, issue).text}{" "}
                <ActionButton size="xs" action={{ id: `issue-${issue.id}-${s.session.id}`, label: issueCopy(m, issue).action, opensDialog: issue.kind === "not-in-project", run: issueRun(s, issue.kind) }} />
                {" "}
              </span>
            ))}
            {own.dismissed.map((issue) => (
              <span key={issue.id}>{`${issueCopy(m, issue).text} (${m.issues_filter_dismissed()})`} </span>
            ))}
          </span>
        )
      },
    },
    ...(filter === "not-in-project" ? [{ id: "project", header: m.nav_projects(), sortValue: () => 0, cell: () => m.sessions_no_project() } satisfies Column<SessionSummary>] : []),
    { id: "provisional", header: m.status_provisional(), hideable: true, defaultHidden: true, sortValue: (s) => (s.provisional ? 1 : 0), cell: (s) => (s.provisional ? m.status_provisional() : "") },
  ]
  const trashedRows = (trashed.data ?? []).filter((t) => needle === "" || t.asset.relativePath.display.toLowerCase().includes(needle))
  const trashedColumns: Column<TrashedAsset_Serialize>[] = [
    { id: "file", header: m.sessions_trashed_file(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (t) => t.asset.relativePath.display, cell: (t) => t.asset.relativePath.display },
    { id: "filter", header: m.run_field_filter(), sortValue: (t) => t.asset.observed.filter ?? "", cell: (t) => t.asset.observed.filter ?? "–" },
    { id: "exposure", header: m.run_field_exposure(), align: "right", sortValue: (t) => t.asset.observed.exposureSeconds ?? 0, cell: (t) => (t.asset.observed.exposureSeconds !== null ? formatExposure(t.asset.observed.exposureSeconds) : "–") },
    { id: "observed", header: m.sessions_trashed_observed(), sortValue: (t) => t.asset.lastObservedAt, cell: (t) => formatDateTime(t.asset.lastObservedAt) },
    { id: "trashedAt", header: m.sessions_trashed_at(), sortValue: (t) => t.episode.trashedAt, cell: (t) => formatDateTime(t.episode.trashedAt) },
    { id: "operation", header: m.sessions_trashed_operation(), truncate: true, sortValue: (t) => t.episode.storageOperationId, cell: (t) => t.episode.storageOperationId },
  ]
  const filtered = needle !== "" || filter !== "all" || withIssues || pending
  const emptyText = needle ? m.sessions_no_match_query({ query: query.trim() }) : withIssues ? m.issues_none() : emptyTitle(m, filter)
  const emptyAction = filtered ? null : <ActionButton action={{ id: "import", label: m.import_open(), opensDialog: true, run: () => follow({ to: "/import" }) }} />
  const shown = filter === "needs-review" ? queue.sessions : (sessions.data ?? [])
  const covered = [...new Set(shown.flatMap(namesOf))]
  const provisionalCount = shown.filter((s) => s.provisional).length
  const scope = [covered.length > 0 ? m.sessions_scope({ locations: covered.join(", ") }) : "", provisionalCount > 0 ? m.sessions_provisional_count({ count: provisionalCount }) : scanning ? m.status_provisional() : ""].filter(Boolean)
  const listed = filter === "needs-review" ? queue.sessions.length : (sessions.data?.length ?? 0)
  // `?open=` is the row whose detail is docked beside the list (063 FR-028); closing it only drops the param.
  const openId = search.open || null
  const openRow = rows.find((s) => s.session.id === openId)
  const addingRow = addingOne ? rows.find((s) => s.session.id === addingOne.id) : undefined
  const open = useSessionDetail(openId, openRow ? sessionLabel(m, openRow.session) : "–", () => setParams({ open: "" }))
  if (filter === "trashed") {
    return (
      <ListPage
        title={m.nav_sessions()}
        summary={trashed.data ? m.sessions_trashed_count({ count: trashedRows.length }) : undefined}
        table={{
          label: m.sessions_table_label({ filter: filterLabel(m, filter) }),
          rows: trashedRows,
          columns: trashedColumns,
          columnsId: "sessions-trashed",
          getRowId: (t) => t.asset.id,
          rowLabel: (t) => t.asset.relativePath.display,
          loading: trashed.isPending,
          error: trashed.error ? { message: readError(m, trashed.error), onRetry: () => void trashed.refetch() } : undefined,
          toolbar: {
            search: { label: m.sessions_trashed_search(), placeholder: m.sessions_trashed_search_placeholder(), value: query, onChange: (q) => setParams({ q }) },
            facets: { items: facets, onChange: (patch) => setParams({ filter: "filter" in patch && typeof patch.filter === "string" ? patch.filter : "" }) },
            matchCount: trashedRows.length,
          },
          empty: <EmptyState icon={Layers} title={needle ? m.sessions_no_match_query({ query: query.trim() }) : m.sessions_empty_trashed()} action={null} />,
        }}
      />
    )
  }
  return (
    <>
    <ListPage
      title={m.nav_sessions()}
      notice={latest === "cleanup" ? (cleanupNotice ?? reportNotice) : (reportNotice ?? cleanupNotice)}
      actions={[{ id: "library-cleanup", label: m.library_cleanup_title(), opensDialog: true, run: () => setCleaning(true) }]}
      summary={(filter === "needs-review" ? !queue.pending : sessions.data) ? [!everySession && listed >= SESSION_PAGE ? m.sessions_first_count({ count: listed }) : m.sessions_light_count({ count: listed }), ...scope].join(" · ") : undefined}
      table={{
        label: m.sessions_table_label({ filter: filterLabel(m, filter) }),
        rows,
        columns,
        columnsId: "sessions",
        getRowId: (s) => s.session.id,
        rowLabel: (s) => sessionLabel(m, s.session),
        activeRowId: openId,
        rowActions: (s) =>
          withIssueItems(
            m,
            [
              { id: "details", label: m.session_details(), run: () => setParams({ open: s.session.id }) },

              ...(filter === "needs-target" ? [{ id: "choose-target", label: m.session_choose_target(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: s.session.id }, search: { step: "target" } }) }] : []),
              ...(filter === "not-in-project" ? [{ id: "add-to-project", label: m.session_add_to_project(), opensDialog: true, run: () => addTo(s) }] : []),
              { id: "open", label: m.project_open_session(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: s.session.id } }) },
              { id: "review", label: m.session_review_frames(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: s.session.id }, search: { step: "review" } }) },
              { id: "archive", label: m.wrapup_archive_title(), opensDialog: true, run: () => setArchiving([s.session.id]) },
            ],
            issuesOf(s),
            issues.callbacks,
          ),
        selection: { selected, onChange: setSelected, rowLabel: (s) => sessionLabel(m, s.session) },
        batchActions: (ids) => [{ id: "add-to-project", label: m.session_add_to_project(), opensDialog: true, run: () => setAdding(ids) }, { id: "archive", label: m.wrapup_archive_title(), opensDialog: true, run: () => setArchiving(ids) }],
        onRowClick: (s) => setParams({ open: s.session.id }),
        groups: byNight
          ? {
              key: (s) => night(s) ?? "",
              label: (key, group) => m.sessions_group_night_count({ night: key ? formatNight(key, true) : "–", count: group.length }),
              compare: (a, b) => b.localeCompare(a),
            }
          : undefined,
        loading: filter === "needs-review" ? queue.pending : sessions.isPending,
        // A failed page of any paged read (sessions, calibration, dashboard) is an error with Retry, never "No light sessions".
        error: filter === "needs-review" && queue.error ? { message: readError(m, queue.error), onRetry: queue.refetch } : failed ? { message: readError(m, failed.error), onRetry: () => void failed.refetch() } : undefined,
        toolbar: {
          search: { label: m.sessions_search(), placeholder: m.sessions_search_placeholder(), value: query, onChange: (q) => setParams({ q }) },
          facets: {
            items: facets,
            onChange: (patch) => {
              const next: Partial<Search> = {}
              if ("filter" in patch) next.filter = typeof patch.filter === "string" ? patch.filter : ""
              if ("issues" in patch) next.issues = parseIssueFilter(patch.issues)
              setParams(next)
            },
          },
          matchCount: rows.length,
          select: {
            label: m.sessions_group(),
            value: byNight ? "night" : "none",
            options: [
              { value: "none", label: m.sessions_group_none() },
              { value: "night", label: m.sessions_group_night() },
            ],
            onChange: (value) => setParams({ group: value === "night" ? "night" : "" }),
          },
        },
        empty: <EmptyState icon={Layers} title={emptyText} action={emptyAction} />,
      }}
      detail={open.detail}
    />
    {open.dialogs}
    {adding ? <AddSessionsToProjectDialog sessions={adding.map((sessionId, i) => {
      const read = addReads[i]?.data
      // The revision is the one the list row shows, never the detail read's: the Target comes from the detail, the decision seen is the row's.
      const shown = rows.find((s) => s.session.id === sessionId)?.session.decisionRevision ?? null
      return { sessionId, targetId: read?.currentTarget ?? null, decisionRevision: shown }
    })} unread={addUnread} newProject={newProject} onClose={() => setAdding(null)} /> : null}
    {addingOne && addingRow ? <AddToProjectDialog session={{ sessionId: addingRow.session.id, groupingRevision: addingRow.session.groupingRevision, decisionRevision: addingRow.session.decisionRevision }} target={null} sessionName={addingOne.name} open onOpenChange={(open) => !open && setAddingOne(null)} /> : null}
    {cleaning ? (
      <LibraryCleanupDialog
        open
        onOpenChange={(open) => !open && setCleaning(false)}
        onReport={(r) => {
          setCleaning(false)
          setCleanup(r)
          setLatest("cleanup")
        }}
      />
    ) : null}
    {archiving ? (
      <ArchiveSessionsDialog
        sessionIds={archiving}
        open
        onOpenChange={(open) => !open && setArchiving(null)}
        onReport={(r) => {
          setReport(r)
          setLatest("archive")
        }}
      />
    ) : null}
    </>
  )
}
