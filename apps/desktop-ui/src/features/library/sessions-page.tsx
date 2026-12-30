/**
 * S11 Sessions (LIB-FR-16 to LIB-FR-18, LIB-FR-22, EQB-FR-01 to EQB-FR-11, EQB-FR-16): the
 * Library's light sessions as `library_sessions_browse` reads them. That one
 * read returns the page, the matched-set total, the group totals and every
 * facet count. The page sends it the Status, Rig and issues facets, the
 * search, the sort and the group, and filters, searches, sorts and groups
 * nothing itself. `?filter=`, `?rig=` (once per picked rig, `none` for No rig),
 * `?group=` and `?q=` carry them; `?issues=with-issues` (the status-bar
 * counters' link) sets the issues facet. The Duplicates filter (LIB-FR-22)
 * walks every page of its set, like Pending work, not the first page only.
 *
 * Two links narrow the rows beyond the Status, Rig and issues facets: `?pending=1`
 * (Home's Pending work set, sent as the sessions to keep) and `?severity=` (with
 * `?library=1` it counts the library's counts a session is a member of). Both go
 * to the read, which cuts the page, totals and counts after them.
 *
 * `?issues=dismissed` is Show dismissed: the sessions holding a dismissed issue,
 * each with Restore in its row menu.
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
import { keepPreviousData, useInfiniteQuery, useQueries, useQuery } from "@tanstack/react-query"
import { useEffect, useState } from "react"
import { Layers } from "lucide-react"
import type { ArchiveProgress, LibraryCleanupReport, SessionBrowseQuery, SessionSortColumn, SessionSummary, TrashedAsset_Serialize } from "@/api/ipc"
import type { IssueKind } from "@/components/app/issue-copy"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Column, Facet } from "@/components/app/contracts"
import type { TableSort } from "@/components/app/data-table"
import { DataTable } from "@/components/app/data-table"
import { EmptyState } from "@/components/app/feedback"
import { useFollowLink } from "@/components/app/links"
import { StatusBadge } from "@/components/app/status"
import { parseIssueFilter, withIssueItems } from "@/components/app/issue-actions"
import { ISSUE_SEVERITIES, issueCopy } from "@/components/app/issue-copy"
import { useRowIssues } from "@/app/row-issues"
import { ListPage } from "@/components/templates/list-page"
import { formatCount, formatDateTime, formatExposure, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { AddSessionsToProjectDialog, AddToProjectDialog, type NewProjectSheet } from "./add-to-project"
import { EditSessionById } from "./edit-session"
import { readFailureText } from "@/components/app/run-result"
import { LibraryCleanupDialog, useCleanupReport } from "./library-cleanup"
import { ArchiveSessionsDialog, useArchiveReport } from "./sessions-archive"
import { pendingSessionIds } from "./pending-work"
import { allSessionsBrowseQuery, dashboardQuery, lastScanQuery, locationsQuery, type SessionsBrowse, sessionsBrowseQuery, sessionQuery, trashedFramesQuery } from "./queries"
import { keyParts, sessionLabel, stackedOf } from "@/components/domain/session-label"
import { pathText } from "@/lib/path-text"
import { useSessionDetail } from "./session-dock"
import { useSessionRowKeys } from "./sessions-row-keys"
import { DuplicatesBadge } from "@/components/domain/duplicates-badge"

/** The Status facet's values, as `?filter=` carries them, and the library filter each reads. */
const FILTERS = { "needs-review": "needs_review", "needs-target": "needs_target", "not-in-project": "not_in_any_project", "needs-calibration": "needs_calibration", duplicates: "duplicates", trashed: "trashed" } as const satisfies Record<string, NonNullable<SessionBrowseQuery["status"]>>
type FilterParam = keyof typeof FILTERS | "all"

function filterOf(value: string | undefined): FilterParam {
  return value !== undefined && Object.hasOwn(FILTERS, value) ? (value as FilterParam) : "all"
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

type Search = { filter?: string; issues?: string; severity?: string; library?: string; q?: string; group?: string; rig?: string | string[]; pending?: string; open?: string }

/** The `?rig=` value for No rig. */
const NO_RIG = "none"
/** A rig id the IPC takes: the command's `Vec<Uuid>` fails on anything else, so the rest never leaves the page. */
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
/** The columns the library sorts by; any other column has no order. */
const SORT_COLUMNS: readonly SessionSortColumn[] = ["session", "night", "filter", "exposure", "frames", "duplicates", "availability", "provisional", "rig"]
/** Newest night first: the library's own default order. */
const DEFAULT_SORT: TableSort = { columnId: "night", direction: "desc" }

/** One session's Trashed frames (LIB-AC-19): the file, its last-observed metadata and the operation that trashed it. A page at a time; More reads the next. */
function TrashedFrames({ sessionId, label }: { sessionId: string; label: string }) {
  const m = useMessages()
  const read = useInfiniteQuery(trashedFramesQuery(sessionId))
  const frames = read.data?.pages.flatMap((page) => page.rows) ?? []
  const columns: Column<TrashedAsset_Serialize>[] = [
    { id: "file", header: m.sessions_trashed_file(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (t) => pathText(t.asset.relativePath), cell: (t) => pathText(t.asset.relativePath) },
    { id: "filter", header: m.run_field_filter(), sortValue: (t) => t.asset.observed.filter ?? "", cell: (t) => t.asset.observed.filter ?? "–" },
    { id: "exposure", header: m.run_field_exposure(), align: "right", sortValue: (t) => t.asset.observed.exposureSeconds ?? 0, cell: (t) => (t.asset.observed.exposureSeconds !== null ? formatExposure(t.asset.observed.exposureSeconds) : "–") },
    { id: "observed", header: m.sessions_trashed_observed(), sortValue: (t) => t.asset.lastObservedAt, cell: (t) => formatDateTime(t.asset.lastObservedAt) },
    { id: "trashedAt", header: m.sessions_trashed_at(), sortValue: (t) => t.episode.trashedAt, cell: (t) => formatDateTime(t.episode.trashedAt) },
    { id: "operation", header: m.sessions_trashed_operation(), truncate: true, sortValue: (t) => t.episode.storageOperationId, cell: (t) => t.episode.storageOperationId },
  ]
  return (
    <>
      <DataTable
        label={label}
        rows={frames}
        columns={columns}
        getRowId={(t) => t.asset.id}
        scroll="none"
        loading={read.isPending}
        error={read.error ? { message: readFailureText(m, read.error), onRetry: () => void read.refetch() } : undefined}
      />
      {read.hasNextPage ? <ActionButton size="xs" action={{ id: `trashed-more-${sessionId}`, label: m.common_more(), run: () => void read.fetchNextPage() }} /> : null}
    </>
  )
}

export function SessionsPage({ newProject }: { newProject: NewProjectSheet }) {
  const m = useMessages()
  const follow = useFollowLink()
  const navigate = useNavigate()
  const search = useSearch({ strict: false }) as Search
  const filter = filterOf(search.filter)
  const issueFilter = parseIssueFilter(search.issues)
  const withIssues = issueFilter === "with-issues"
  const showDismissed = issueFilter === "dismissed"
  const query = search.q ?? ""
  const picked = [search.rig ?? []].flat()
  const [sort, setSort] = useState<TableSort>(DEFAULT_SORT)
  const [selected, setSelected] = useState<string[]>([])
  const [archiving, setArchiving] = useState<string[] | null>(null)
  const [adding, setAdding] = useState<string[] | null>(null)
  // Add to Project names each session's Target, so the selected sessions are read once for it.
  const addReads = useQueries({ queries: (adding ?? []).map((id) => sessionQuery(id)) })
  const addFailed = addReads.find((r) => r.error)
  const addUnread = addFailed ? readFailureText(m, addFailed.error) : addReads.some((r) => r.isPending) ? m.home_reading() : undefined
  // The row's session is read from the list while the dialog is open, so a refresh after a refused add shows the row as it is now.
  const [addingOne, setAddingOne] = useState<{ id: string; name: string } | null>(null)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [report, setReport] = useState<ArchiveProgress | null>(null)
  const reportNotice = useArchiveReport(report, () => setReport(null))
  const [cleaning, setCleaning] = useState(false)
  const [cleanup, setCleanup] = useState<LibraryCleanupReport | null>(null)
  const cleanupNotice = useCleanupReport(cleanup, () => setCleanup(null))
  // The latest report shows first; closing it shows the other.
  const [latest, setLatest] = useState<"archive" | "cleanup">("archive")
  // `?group=night` and `?group=rig` show the rows under one header per night or rig, ordered and counted by the library.
  const groupBy = search.group === "night" || search.group === "rig" ? search.group : "none"
  const pending = String(search.pending) === "1"
  // `?pending=1`: exactly the sessions Home's Pending work counts (same function).
  const dashboard = useQuery({ ...dashboardQuery(), enabled: pending })
  const calibration = useQuery({ ...allSessionsBrowseQuery({ status: "needs_calibration" }), enabled: pending && (dashboard.data?.topLine.needsCalibration ?? 0) > 0 })
  // The needs-calibration members share this read's key, so it can hold data while Home counts none: only a count above zero reads it.
  const pendingIds = pending && dashboard.data && (dashboard.data.topLine.needsCalibration === 0 || calibration.data) ? pendingSessionIds(dashboard.data, dashboard.data.topLine.needsCalibration > 0 ? (calibration.data?.rows ?? []) : []) : null
  // `?severity=` keeps only that severity's issues. Without `?library=1` it reads the issues a session owns; with it, the library's own counts the session is a member of count too (J38 S2).
  const severity = ISSUE_SEVERITIES.find((s) => s === search.severity)
  const browseArgs: SessionsBrowse = {
    status: filter === "all" ? null : FILTERS[filter],
    rig: picked.length > 0 ? { equipmentIds: picked.filter((id) => UUID.test(id)), includeNoRig: picked.includes(NO_RIG) } : null,
    withIssues,
    severity: withIssues && severity ? severity : null,
    libraryIssues: withIssues && search.library !== undefined,
    dismissedIssues: showDismissed,
    // Pending work: Home's own set, read once it is known.
    sessionIds: pending && pendingIds ? [...pendingIds] : null,
    search: query.trim() === "" ? null : query.trim(),
    sort: { column: SORT_COLUMNS.find((c) => c === sort.columnId) ?? "night", descending: sort.direction === "desc" },
    group: groupBy,
  }
  // Pending work and the Duplicates filter (LIB-FR-22) walk every page of their set; any other view reads its first page.
  const everySession = pending || filter === "duplicates"
  // Pending's set is Home's, so its rows stay hidden until that set is known: no earlier or cached walk stands in for it.
  const awaitingPending = pending && pendingIds === null
  // The previous first page may belong to another filter, so it only feeds the membership ids below and is never displayed (`read`, loading).
  const firstPage = useQuery({ ...sessionsBrowseQuery(browseArgs), enabled: !everySession, placeholderData: keepPreviousData })
  const walked = useQuery({ ...allSessionsBrowseQuery(browseArgs), enabled: everySession && !awaitingPending })
  const browse = everySession ? walked : firstPage
  const issues = useRowIssues()
  const onRowKey = useSessionRowKeys(issues)
  const showing = awaitingPending || browse.isPlaceholderData ? undefined : browse.data
  const read = showing
  // The rows, total, group totals and facet counts are the library's, whatever link narrowed them.
  const rows = read?.rows ?? []
  const total = read?.total ?? 0
  // Row membership in the library's three counts, read for the rows on screen only and to the last page: a row's Restore never depends on its place in a Status list.
  // The ids come from the last page read, placeholder included, so a sort or search change keeps the membership keys while the new page loads; Pending still waits for its set.
  // A membership read keeps no placeholder: when the ids change, a row's flags stay unknown until the new reads answer, never the old ids' flags.
  const rowIds = (awaitingPending ? [] : (browse.data?.rows ?? [])).map((s) => s.session.id)
  const memberQuery = (status: SessionsBrowse["status"]) => ({ ...allSessionsBrowseQuery({ status, sessionIds: rowIds }), enabled: rowIds.length > 0 })
  const members = [
    ["needs-target", useQuery(memberQuery("needs_target")).data],
    ["not-in-project", useQuery(memberQuery("not_in_any_project")).data],
    ["needs-calibration", useQuery(memberQuery("needs_calibration")).data],
  ] as const
  const memberOf = (s: SessionSummary): IssueKind[] => members.filter(([, read]) => read?.rows.some((r) => r.session.id === s.session.id)).map(([kind]) => kind)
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
  const failed = [browse, ...(pending ? [dashboard, calibration] : [])].find((q) => q.error)
  const setParams = (patch: Partial<Search>) =>
    void navigate({
      to: "/sessions",
      search: (prev: Search) => Object.fromEntries(Object.entries({ ...prev, ...patch }).filter(([, v]) => v !== undefined && v !== "" && !(Array.isArray(v) && v.length === 0))),
      replace: true,
    })
  // A saved rig the library does not list (a stale link) is dropped from the URL once the facet is read.
  const rigOptions = read?.facets.rig ?? []
  useEffect(() => {
    if (!read || browse.isPlaceholderData) return
    const known = new Set(rigOptions.map((r) => r.equipmentId ?? NO_RIG))
    const kept = picked.filter((id) => known.has(id))
    if (kept.length !== picked.length) setParams({ rig: kept })
  })
  const status = read?.facets.status
  const statusCount = (f: FilterParam): number | undefined =>
    !status ? undefined : f === "needs-review" ? status.needsReview : f === "needs-target" ? status.needsTarget : f === "not-in-project" ? status.notInAnyProject : f === "needs-calibration" ? status.needsCalibration : f === "duplicates" ? status.duplicates : f === "trashed" ? status.trashed : status.all
  const statusFacet: Facet = {
    id: "filter",
    label: m.sessions_facet_status(),
    kind: "single",
    value: filter === "all" ? "" : filter,
    allCount: status?.all,
    options: (["needs-review", "needs-target", "not-in-project", "needs-calibration", "duplicates", "trashed"] as const).map((f) => ({ value: f, label: filterLabel(m, f), count: statusCount(f) })),
  }
  const rigFacet: Facet = {
    id: "rig",
    label: m.sessions_column_rig(),
    kind: "multi",
    value: picked,
    options: rigOptions.map((r) => ({ value: r.equipmentId ?? NO_RIG, label: r.name ?? m.session_no_rig(), count: r.count })),
  }
  const issuesFacet: Facet = {
    id: "issues",
    label: m.issues_title(),
    kind: "single",
    value: issueFilter,
    // Show dismissed is a view of the owning page, not a counted facet.
    options: [
      { value: "with-issues", label: m.issues_filter_with_issues(), count: read?.facets.withIssues },
      { value: "dismissed", label: m.issues_filter_dismissed() },
    ],
  }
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
    // The rig is its confirmed one by name; a suggested or needs-review rig reads No rig (EQB-FR-20).
    { id: "rig", header: m.sessions_column_rig(), hideable: true, truncate: true, sortValue: (s) => s.rig?.name ?? null, cell: (s) => s.rig?.name ?? m.session_no_rig() },
    { id: "location", header: m.home_column_location(), truncate: true, static: true, cell: (s) => namesOf(s).join(", ") || "–" },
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
      static: true,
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
            {stackedOf(s.session.key) !== null && <span>{stackedOf(s.session.key) === "master" ? m.session_stack_warning_master() : m.session_stack_warning({ count: stackedOf(s.session.key) as number })} </span>}
            {own.dismissed.map((issue) => (
              <span key={issue.id}>{`${issueCopy(m, issue).text} (${m.issues_filter_dismissed()})`} </span>
            ))}
          </span>
        )
      },
    },
    ...(filter === "not-in-project" ? [{ id: "project", header: m.nav_projects(), static: true, cell: () => m.sessions_no_project() } satisfies Column<SessionSummary>] : []),
    { id: "provisional", header: m.status_provisional(), hideable: true, defaultHidden: true, sortValue: (s) => (s.provisional ? 1 : 0), cell: (s) => (s.provisional ? m.status_provisional() : "") },
  ]
  const filtered = query.trim() !== "" || filter !== "all" || issueFilter !== "" || pending || picked.length > 0
  const emptyText = query.trim() !== "" ? m.sessions_no_match_query({ query: query.trim() }) : issueFilter !== "" ? m.issues_none() : emptyTitle(m, filter)
  const emptyAction = filtered ? null : <ActionButton action={{ id: "import", label: m.import_open(), opensDialog: true, run: () => follow({ to: "/import" }) }} />
  const covered = [...new Set(rows.flatMap(namesOf))]
  const provisionalCount = rows.filter((s) => s.provisional).length
  const scope = [covered.length > 0 ? m.sessions_scope({ locations: covered.join(", ") }) : "", provisionalCount > 0 ? m.sessions_provisional_count({ count: provisionalCount }) : scanning ? m.status_provisional() : ""].filter(Boolean)
  // The headers count each group over the whole matched set, as the library read it.
  const totals = new Map((read?.groups ?? []).map((g) => [g.key ?? "", g.count]))
  const groupCount = (key: string, shown: SessionSummary[]) => totals.get(key) ?? shown.length
  const groupKey = (s: SessionSummary) => (groupBy === "rig" ? (s.rig?.equipmentId ?? "") : (night(s) ?? ""))
  // `?open=` is the row whose detail is docked beside the list (063 FR-028); closing it only drops the param.
  const openId = search.open || null
  const openRow = rows.find((s) => s.session.id === openId)
  const addingRow = addingOne ? rows.find((s) => s.session.id === addingOne.id) : undefined
  const open = useSessionDetail(openId, openRow ? sessionLabel(m, openRow.session) : "–", () => setParams({ open: "" }))
  return (
    <>
    <ListPage
      title={m.nav_sessions()}
      notice={latest === "cleanup" ? (cleanupNotice ?? reportNotice) : (reportNotice ?? cleanupNotice)}
      actions={[{ id: "library-cleanup", label: m.library_cleanup_title(), opensDialog: true, run: () => setCleaning(true) }]}
      summary={read ? [rows.length < total ? m.sessions_first_count({ count: rows.length }) : m.sessions_light_count({ count: total }), ...scope].join(" · ") : undefined}
      table={{
        label: m.sessions_table_label({ filter: filterLabel(m, filter) }),
        rows,
        columns,
        columnsId: "sessions",
        getRowId: (s) => s.session.id,
        rowLabel: (s) => sessionLabel(m, s.session),
        // The library orders the rows and their groups; the table keeps that order.
        ordered: true,
        expand: filter === "trashed" ? { render: (s) => <TrashedFrames sessionId={s.session.id} label={sessionLabel(m, s.session)} /> } : undefined,
        sort,
        onSortChange: setSort,
        activeRowId: openId,
        rowActions: (s) =>
          withIssueItems(
            m,
            [
              { id: "details", label: m.session_details(), run: () => setParams({ open: s.session.id }) },
              // Edit… and Confirm rig are for a live session: a Trashed or replaced one takes no write.
              ...(s.availability !== "trashed" && s.successors.length === 0
                ? [
                    { id: "edit", label: m.session_edit(), opensDialog: true, run: () => setEditingId(s.session.id) },
                    ...(s.rig == null ? [{ id: "confirm-rig", label: m.session_confirm_rig(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: s.session.id }, search: { step: "rig" } }) }] : []),
                  ]
                : []),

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
        onRowKey,
        groups:
          groupBy === "none"
            ? undefined
            : {
                key: groupKey,
                label: (key, group) =>
                  groupBy === "rig"
                    ? m.sessions_group_rig_count({ rig: key ? (group[0]?.rig?.name ?? "–") : m.session_no_rig(), count: groupCount(key, group) })
                    : m.sessions_group_night_count({ night: key ? formatNight(key, true) : "–", count: groupCount(key, group) }),
              },
        loading: (browse.isPending || browse.isPlaceholderData || awaitingPending) && !failed,
        // A failed page of any paged read (sessions, calibration, dashboard) is an error with Retry, never "No light sessions".
        error: failed ? { message: readFailureText(m, failed.error), onRetry: () => void failed.refetch() } : undefined,
        toolbar: {
          search: { label: m.sessions_search(), placeholder: m.sessions_search_placeholder(), value: query, onChange: (q) => setParams({ q }) },
          facets: {
            items: [statusFacet, rigFacet, issuesFacet],
            onChange: (patch) => {
              const next: Partial<Search> = {}
              if ("filter" in patch) next.filter = typeof patch.filter === "string" ? patch.filter : ""
              if ("issues" in patch) next.issues = parseIssueFilter(patch.issues)
              if ("rig" in patch) next.rig = Array.isArray(patch.rig) ? patch.rig : []
              setParams(next)
            },
          },
          matchCount: total,
          select: {
            label: m.sessions_group(),
            value: groupBy,
            options: [
              { value: "none", label: m.sessions_group_none() },
              { value: "night", label: m.sessions_group_night() },
              { value: "rig", label: m.sessions_group_rig() },
            ],
            onChange: (value) => setParams({ group: value === "night" || value === "rig" ? value : "" }),
          },
        },
        empty: <EmptyState icon={Layers} title={emptyText} action={emptyAction} />,
      }}
      detail={open.detail}
    />
    {open.dialogs}
    {editingId ? <EditSessionById sessionId={editingId} onClose={() => setEditingId(null)} /> : null}
    {adding ? <AddSessionsToProjectDialog sessions={adding.map((sessionId, i) => {
      const query = addReads[i]
      // A read in flight or failed is not settled, even over cached data.
      const read = query && !query.isFetching && !query.error ? query.data : undefined
      // The revision is the one the list row shows, never the detail read's: the Target comes from the detail, the decision seen is the row's.
      const shownRow = rows.find((s) => s.session.id === sessionId)
      const shown = shownRow?.session.decisionRevision ?? null
      // Offline in the row or the detail read, or a failed read: a chosen session that is not available cannot join; one in flight is not settled.
      const available = query?.error && !query.isFetching ? false : read ? read.detail.summary.availability === "available" && (shownRow?.availability ?? "available") === "available" : null
      return { sessionId, targetId: read?.currentTarget ?? null, decisionRevision: shown, available, name: shownRow ? sessionLabel(m, shownRow.session) : undefined }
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
