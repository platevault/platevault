/**
 * S11 Sessions (LIB-FR-16 to LIB-FR-18, EQB-FR-01 to EQB-FR-11, EQB-FR-16): the
 * Library's light sessions as `library_sessions_browse` reads them. That one
 * read returns the page, the matched-set total, the group totals and every
 * facet count. The page sends it the Status, Rig and issues facets, the
 * search, the sort and the group, and filters, searches, sorts and groups
 * nothing itself. `?filter=`, `?rig=` (once per picked rig, `none` for No rig),
 * `?group=` and `?q=` carry them; `?issues=with-issues` (the status-bar
 * counters' link) sets the issues facet.
 *
 * Two links narrow the rows beyond what the read can, because the library has
 * no read for them: `?pending=1` (Home's Pending work set) and `?severity=`.
 * Both keep a client-side narrowing of the rows read, and count the rows left.
 *
 * The empty state (W5, astro-plan-ceg4g): an empty library offers Import…
 * in place; with rows hidden by a filter or the search, it names what hides
 * them and adds no second reset, since the chip row already offers Clear.
 * The page has no Import button of its own: the window toolbar's Import…
 * is the one.
 */
import { useNavigate, useSearch } from "@tanstack/react-router"
import { keepPreviousData, useQueries, useQuery } from "@tanstack/react-query"
import { useEffect, useState } from "react"
import { Layers } from "lucide-react"
import type { ArchiveProgress, ExpectedSession, LibraryCleanupReport, SessionBrowseQuery, SessionSortColumn, SessionSummary, TrashedAsset_Serialize } from "@/api/ipc"
import type { IssueKind } from "@/components/app/issue-copy"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Column, Facet } from "@/components/app/contracts"
import type { TableSort } from "@/components/app/data-table"
import { EmptyState } from "@/components/app/feedback"
import { useFollowLink } from "@/components/app/links"
import { StatusBadge } from "@/components/app/status"
import { parseIssueFilter, withIssueItems } from "@/components/app/issue-actions"
import { issueCopy } from "@/components/app/issue-copy"
import { useRowIssues } from "@/app/row-issues"
import { ListPage } from "@/components/templates/list-page"
import { formatCount, formatDateTime, formatExposure, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { AddSessionsToProjectDialog, AddToProjectDialog, type NewProjectSheet } from "./add-to-project"
import { readError } from "./parts"
import { LibraryCleanupDialog, useCleanupReport } from "./library-cleanup"
import { ArchiveSessionsDialog, useArchiveReport } from "./sessions-archive"
import { pendingSessionIds } from "./pending-work"
import { allSessionsBrowseQuery, dashboardQuery, lastScanQuery, locationsQuery, type SessionsBrowse, sessionsBrowseQuery, sessionQuery, trashedAssetsQuery } from "./queries"
import { keyParts, sessionLabel } from "@/components/domain/session-label"

/** The Status facet's values, as `?filter=` carries them, and the library filter each reads. */
const FILTERS = { "needs-review": "needs_review", "needs-target": "needs_target", "not-in-project": "not_in_any_project", "needs-calibration": "needs_calibration", trashed: "trashed" } as const satisfies Record<string, NonNullable<SessionBrowseQuery["status"]>>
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
    case "trashed":
      return m.sessions_empty_trashed()
  }
}

type Search = { filter?: string; issues?: string; severity?: string; library?: string; q?: string; group?: string; rig?: string | string[]; pending?: string }

/** The `?rig=` value for No rig. */
const NO_RIG = "none"
/** The columns the library sorts by; any other column has no order. */
const SORT_COLUMNS: readonly SessionSortColumn[] = ["session", "night", "filter", "exposure", "frames", "availability", "provisional", "rig"]
/** Newest night first: the library's own default order. */
const DEFAULT_SORT: TableSort = { columnId: "night", direction: "desc" }

export function SessionsPage({ newProject }: { newProject: NewProjectSheet }) {
  const m = useMessages()
  const follow = useFollowLink()
  const navigate = useNavigate()
  const search = useSearch({ strict: false }) as Search
  const filter = filterOf(search.filter)
  const withIssues = parseIssueFilter(search.issues) === "with-issues"
  const query = search.q ?? ""
  const picked = [search.rig ?? []].flat()
  const [sort, setSort] = useState<TableSort>(DEFAULT_SORT)
  const [selected, setSelected] = useState<string[]>([])
  const [archiving, setArchiving] = useState<string[] | null>(null)
  const [adding, setAdding] = useState<string[] | null>(null)
  // Add to Project names each session's Target, so the selected sessions are read once for it.
  const addReads = useQueries({ queries: (adding ?? []).map((id) => sessionQuery(id)) })
  const addFailed = addReads.find((r) => r.error)
  const addUnread = addFailed ? readError(m, addFailed.error) : addReads.some((r) => r.isPending) ? m.home_reading() : undefined
  const [addingOne, setAddingOne] = useState<{ session: ExpectedSession; name: string } | null>(null)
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
  // `?severity=` keeps only that severity's issues. Without `?library=1` it reads the issues a session owns; with it, the library's own counts the session is a member of count too (J38 S2).
  const severity = search.severity
  const severityNarrowing = withIssues && severity !== undefined
  const ownOnly = severity !== undefined && search.library === undefined
  // Trashed lists frames (LIB-FR-18), not sessions: the read there serves only the facet counts.
  const browseArgs: SessionsBrowse = {
    status: filter === "all" ? null : FILTERS[filter],
    rig: picked.length > 0 ? { equipmentIds: picked.filter((id) => id !== NO_RIG), includeNoRig: picked.includes(NO_RIG) } : null,
    // The severity link counts the library's own issue counts too, which the library's issue set does not: it reads every row and narrows below.
    withIssues: withIssues && !severityNarrowing,
    search: query.trim() === "" ? null : query.trim(),
    sort: { column: SORT_COLUMNS.find((c) => c === sort.columnId) ?? "night", descending: sort.direction === "desc" },
    group: groupBy,
  }
  // Pending work counts every session, so its list reads every page, not the first 500.
  const browse = useQuery({ ...(pending ? allSessionsBrowseQuery(browseArgs) : sessionsBrowseQuery(browseArgs)), placeholderData: keepPreviousData })
  const trashed = useQuery({ ...trashedAssetsQuery(), enabled: filter === "trashed" })
  const issues = useRowIssues()
  // Row membership in the library's three counts: the same filtered reads the Status facet lists. Pending work counts every session, so its membership reads every page too.
  const memberQuery = (status: SessionsBrowse["status"]) => (pending ? allSessionsBrowseQuery({ status }) : sessionsBrowseQuery({ status }))
  const members = [
    ["needs-target", useQuery(memberQuery("needs_target")).data],
    ["not-in-project", useQuery(memberQuery("not_in_any_project")).data],
    ["needs-calibration", useQuery(memberQuery("needs_calibration")).data],
  ] as const
  const memberOf = (s: SessionSummary): IssueKind[] => members.filter(([, read]) => read?.rows.some((r) => r.session.id === s.session.id)).map(([kind]) => kind)
  const issuesOf = (s: SessionSummary) => issues.ofSession(s.session.id, memberOf(s))
  const addTo = (s: SessionSummary) => setAddingOne({ session: { sessionId: s.session.id, groupingRevision: s.session.groupingRevision, decisionRevision: s.session.decisionRevision }, name: sessionLabel(m, s.session) })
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
  const calibration = useQuery({ ...allSessionsBrowseQuery({ status: "needs_calibration" }), enabled: pending && (dashboard.data?.topLine.needsCalibration ?? 0) > 0 })
  // The needs-calibration members share this read's key, so it can hold data while Home counts none: only a count above zero reads it.
  const pendingIds = pending && dashboard.data && (dashboard.data.topLine.needsCalibration === 0 || calibration.data) ? pendingSessionIds(dashboard.data, dashboard.data.topLine.needsCalibration > 0 ? (calibration.data?.rows ?? []) : []) : null
  const failed = [browse, ...(pending ? [dashboard, calibration] : [])].find((q) => q.error)
  const setParams = (patch: Partial<Search>) =>
    void navigate({
      to: "/sessions",
      search: (prev: Search) => Object.fromEntries(Object.entries({ ...prev, ...patch }).filter(([, v]) => v !== undefined && v !== "" && !(Array.isArray(v) && v.length === 0))),
      replace: true,
    })
  const read = browse.data
  // The rows as the library lists them; only the two links above narrow them here.
  const narrowed = pending || severityNarrowing
  const matchesSeverity = (s: SessionSummary) => !severityNarrowing || (ownOnly ? issues.of({ kind: "session", id: s.session.id }) : issuesOf(s)).live.some((issue) => issue.severity === severity)
  const rows = (read?.rows ?? []).filter((s) => (!pending || pendingIds?.has(s.session.id)) && matchesSeverity(s))
  const total = narrowed ? rows.length : (read?.total ?? 0)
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
    !status ? undefined : f === "needs-review" ? status.needsReview : f === "needs-target" ? status.needsTarget : f === "not-in-project" ? status.notInAnyProject : f === "needs-calibration" ? status.needsCalibration : f === "trashed" ? status.trashed : status.all
  const statusFacet: Facet = {
    id: "filter",
    label: m.sessions_facet_status(),
    kind: "single",
    value: filter === "all" ? "" : filter,
    options: (["needs-review", "needs-target", "not-in-project", "needs-calibration", "trashed"] as const).map((f) => ({ value: f, label: filterLabel(m, f), count: statusCount(f) })),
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
    value: withIssues ? "with-issues" : "",
    options: [{ value: "with-issues", label: m.issues_filter_with_issues(), count: read?.facets.withIssues }],
  }
  const needle = query.trim().toLowerCase()
  const locationNames = new Map((locations.data ?? []).map((l) => [l.location.id, l.location.name]))
  const namesOf = (s: SessionSummary) => s.locationIds.flatMap((id) => locationNames.get(id) ?? [])
  const night = (s: SessionSummary) => keyParts(s.session.key).night
  const columns: Column<SessionSummary>[] = [
    { id: "session", header: m.session_label(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (s) => sessionLabel(m, s.session), cell: (s) => sessionLabel(m, s.session) },
    { id: "night", header: m.session_observing_night(), sortValue: night, cell: (s) => (night(s) ? formatNight(night(s)!, true) : "–") },
    { id: "filter", header: m.run_field_filter(), sortValue: (s) => keyParts(s.session.key).filter, cell: (s) => keyParts(s.session.key).filter ?? "–" },
    { id: "exposure", header: m.run_field_exposure(), align: "right", sortValue: (s) => keyParts(s.session.key).exposure, cell: (s) => (keyParts(s.session.key).exposure !== null ? formatExposure(keyParts(s.session.key).exposure!) : "–") },
    { id: "frames", header: m.sessions_column_frames(), align: "right", sortValue: (s) => s.captureCount, cell: (s) => formatCount(s.captureCount) },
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
  const trashedRows = (trashed.data ?? []).filter((t) => needle === "" || t.asset.relativePath.display.toLowerCase().includes(needle))
  const trashedColumns: Column<TrashedAsset_Serialize>[] = [
    { id: "file", header: m.sessions_trashed_file(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (t) => t.asset.relativePath.display, cell: (t) => t.asset.relativePath.display },
    { id: "filter", header: m.run_field_filter(), sortValue: (t) => t.asset.observed.filter ?? "", cell: (t) => t.asset.observed.filter ?? "–" },
    { id: "exposure", header: m.run_field_exposure(), align: "right", sortValue: (t) => t.asset.observed.exposureSeconds ?? 0, cell: (t) => (t.asset.observed.exposureSeconds !== null ? formatExposure(t.asset.observed.exposureSeconds) : "–") },
    { id: "observed", header: m.sessions_trashed_observed(), sortValue: (t) => t.asset.lastObservedAt, cell: (t) => formatDateTime(t.asset.lastObservedAt) },
    { id: "trashedAt", header: m.sessions_trashed_at(), sortValue: (t) => t.episode.trashedAt, cell: (t) => formatDateTime(t.episode.trashedAt) },
    { id: "operation", header: m.sessions_trashed_operation(), truncate: true, sortValue: (t) => t.episode.storageOperationId, cell: (t) => t.episode.storageOperationId },
  ]
  const filtered = needle !== "" || filter !== "all" || withIssues || pending || picked.length > 0
  const emptyText = needle ? m.sessions_no_match_query({ query: query.trim() }) : withIssues ? m.issues_none() : emptyTitle(m, filter)
  const emptyAction = filtered ? null : <ActionButton action={{ id: "import", label: m.import_open(), opensDialog: true, run: () => follow({ to: "/import" }) }} />
  const covered = [...new Set(rows.flatMap(namesOf))]
  const provisionalCount = rows.filter((s) => s.provisional).length
  const scope = [covered.length > 0 ? m.sessions_scope({ locations: covered.join(", ") }) : "", provisionalCount > 0 ? m.sessions_provisional_count({ count: provisionalCount }) : scanning ? m.status_provisional() : ""].filter(Boolean)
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
            facets: { items: [statusFacet], onChange: (patch) => setParams({ filter: "filter" in patch && typeof patch.filter === "string" ? patch.filter : "" }) },
            matchCount: trashedRows.length,
          },
          empty: <EmptyState icon={Layers} title={needle ? m.sessions_no_match_query({ query: query.trim() }) : m.sessions_empty_trashed()} action={null} />,
        }}
      />
    )
  }
  // The headers count each group over the whole matched set, as the library read it.
  const totals = new Map((read?.groups ?? []).map((g) => [g.key ?? "", g.count]))
  const groupCount = (key: string, shown: SessionSummary[]) => (narrowed ? shown.length : (totals.get(key) ?? shown.length))
  const groupKey = (s: SessionSummary) => (groupBy === "rig" ? (s.rig?.equipmentId ?? "") : (night(s) ?? ""))
  return (
    <>
    <ListPage
      title={m.nav_sessions()}
      notice={latest === "cleanup" ? (cleanupNotice ?? reportNotice) : (reportNotice ?? cleanupNotice)}
      actions={[{ id: "library-cleanup", label: m.library_cleanup_title(), opensDialog: true, run: () => setCleaning(true) }]}
      summary={read ? [!pending && !narrowed && rows.length < total ? m.sessions_first_count({ count: rows.length }) : m.sessions_light_count({ count: total }), ...scope].join(" · ") : undefined}
      table={{
        label: m.sessions_table_label({ filter: filterLabel(m, filter) }),
        rows,
        columns,
        columnsId: "sessions",
        getRowId: (s) => s.session.id,
        rowLabel: (s) => sessionLabel(m, s.session),
        // The library orders the rows and their groups; the table keeps that order.
        ordered: true,
        sort,
        onSortChange: setSort,
        rowActions: (s) =>
          withIssueItems(
            m,
            [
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
        onRowClick: (s) => follow({ to: "/sessions/$sessionId", params: { sessionId: s.session.id } }),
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
        loading: browse.isPending,
        // A failed page of any paged read (sessions, calibration, dashboard) is an error with Retry, never "No light sessions".
        error: failed ? { message: readError(m, failed.error), onRetry: () => void failed.refetch() } : undefined,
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
    />
    {adding ? <AddSessionsToProjectDialog sessions={adding.map((sessionId, i) => {
      const read = addReads[i]?.data
      return { sessionId, targetId: read?.currentTarget ?? null }
    })} unread={addUnread} newProject={newProject} onClose={() => setAdding(null)} /> : null}
    {addingOne ? <AddToProjectDialog session={addingOne.session} target={null} sessionName={addingOne.name} open onOpenChange={(open) => !open && setAddingOne(null)} /> : null}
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
