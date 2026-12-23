/**
 * The library reads and writes of Home, Sessions, session intake and Import
 * (src/api). The Rust catalog is the truth: every read is a `libraryQuery`,
 * and a write refreshes the reads it can change once it settles.
 *
 * `homeWrite` refreshes after success and after `conflict`: a stale revision
 * means the read is old, so the next attempt must read the current one. Any
 * other failure keeps the reads, and the caller keeps the user's draft, as
 * they are. `importWrite` does the same for the import's own read and the
 * import list: the page shows an import only as `import_status` reads it,
 * never from the reply to the write, so a start or a Retry settles from the
 * durable status.
 */
import { infiniteQueryOptions, queryOptions, type QueryClient, type QueryKey } from "@tanstack/react-query"
import { type ActionResult, data, type ImportListState, type LibraryCommand, libraryReads, type SessionBrowse, type SessionBrowseQuery } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"

/** How many sessions one Sessions read lists; the page names the rest it does not show. */
export const SESSION_PAGE = 500
/** How many Trashed frames one read lists; More reads the next page. */
export const TRASHED_PAGE = 500

/** The Sessions filters the library computes (LIB-FR-17, LIB-FR-18), `null` for all light sessions. */
export type SessionFilter = "needs_target" | "not_in_any_project" | "needs_calibration" | "duplicates" | "trashed"

export const locationsQuery = () => libraryQuery("libraryListLocations")
/** The Projects that hold a session: one read, whatever the Project count. */
export const holdingProjectsQuery = (sessionId: string) => libraryQuery("projectHoldingSession", sessionId)
export const newCapturesQuery = () => libraryQuery("libraryNewCaptures")
/** One Captures location's last scan: `library_list_operations` lists newest first, so the first row is it. */
export const lastScanQuery = (locationId: string) => libraryQuery("libraryListOperations", locationId, 0, 1)
export const filterCountsQuery = () => libraryQuery("librarySessionFilterCounts")
/** One page of the Sessions read, `offset` sessions in. */
export const sessionsPageQuery = (filter: SessionFilter | null, offset: number) => libraryQuery("libraryListSessions", null, false, filter, offset, SESSION_PAGE)
export const sessionsQuery = (filter: SessionFilter | null) => sessionsPageQuery(filter, 0)
/** Every session of `filter`, all pages: the Calibration master detail lists every session to assign to. */
export const allSessionsQuery = (filter: SessionFilter | null) =>
  queryOptions({
    // A limit of MAX_SAFE_INTEGER keys "every page" apart from the first-page read.
    queryKey: libraryKey("libraryListSessions", null, false, filter, 0, Number.MAX_SAFE_INTEGER),
    queryFn: () => readAllPages((offset) => data(libraryReads.libraryListSessions(null, false, filter, offset, SESSION_PAGE))),
  })
/** What one Sessions browse read narrows, sorts and groups by: everything but the page (EQB-FR-03). */
export type SessionsBrowse = Omit<SessionBrowseQuery, "after" | "limit">
/** The Sessions page's one read (EQB-FR-16): its first page, the matched-set total, group totals and every facet count. */
export const sessionsBrowseQuery = (browse: SessionsBrowse) => libraryQuery("librarySessionsBrowse", { ...browse, after: null, limit: SESSION_PAGE })
/**
 * Every match of `browse`, walked page by page on the library's keyset cursor
 * (073 data-model, Paging): a session matched for the whole walk is read
 * exactly once, and one that leaves the set after it was read shifts nothing.
 * The total is the rows read; groups and facets are the last page's. A write
 * mid-walk refreshes this read, which picks up what the walk missed.
 */
export async function walkSessionsBrowse(browse: SessionsBrowse): Promise<SessionBrowse> {
  const rows: SessionBrowse["rows"] = []
  let after: string | null = null
  for (;;) {
    const page: SessionBrowse = await data(libraryReads.librarySessionsBrowse({ ...browse, after, limit: SESSION_PAGE }))
    rows.push(...page.rows)
    if (!page.next) return { ...page, rows, total: rows.length, next: null }
    after = page.next
  }
}
/** Pending work, the rows' Library membership and the needs-calibration list: every match of `browse` (`walkSessionsBrowse`). */
export const allSessionsBrowseQuery = (browse: SessionsBrowse) =>
  queryOptions({ queryKey: [...libraryKey("librarySessionsBrowse"), "walk", browse] as const, queryFn: () => walkSessionsBrowse(browse) })
/** One session's Trashed frames (LIB-AC-19), a page at a time on the library's keyset cursor; More reads the next. */
export const trashedFramesQuery = (sessionId: string) =>
  infiniteQueryOptions({
    queryKey: libraryKey("libraryTrashedAssets", sessionId),
    queryFn: ({ pageParam }) => data(libraryReads.libraryTrashedAssets(sessionId, pageParam, TRASHED_PAGE)),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next,
  })
export const sessionQuery = (sessionId: string) => libraryQuery("librarySession", sessionId)
/** The adopted masters the Calibration page lists, every kind (`?master=` opens one); hidden masters stay out. */
export const mastersPageQuery = (offset: number) => libraryQuery("calibrationListInputs", null, "master", null, false, offset, SESSION_PAGE)

/** Every row of a paged read: pages of `SESSION_PAGE` until one comes back short. */
export async function readAllPages<T>(page: (offset: number) => Promise<T[]>): Promise<T[]> {
  const all: T[] = []
  for (;;) {
    const rows = await page(all.length)
    all.push(...rows)
    if (rows.length < SESSION_PAGE) return all
  }
}

/** Every detected master candidate (CAL-FR-06), all pages; under `calibrationListInputs`, so an adoption refreshes it. */
export const allCandidatesQuery = (client: QueryClient) => ({
  queryKey: ["library", "calibrationListInputs", "all-candidate-pages"] as const,
  queryFn: () => readAllPages((offset) => client.fetchQuery({ ...libraryQuery("calibrationListInputs", null, "candidate", null, false, offset, SESSION_PAGE), staleTime: 0 })),
})

/** Every raw calibration set, all pages: what names a raw-set process's camera, filter and night. */
export const allRawSetInputsQuery = (client: QueryClient) => ({
  queryKey: ["library", "calibrationListInputs", "all-raw-set-pages"] as const,
  queryFn: () => readAllPages((offset) => client.fetchQuery({ ...libraryQuery("calibrationListInputs", null, "raw_set", null, false, offset, SESSION_PAGE), staleTime: 0 })),
})

/** Every adopted master, all pages; under `calibrationListInputs`, so a library write refreshes it. */
export const allMastersQuery = (client: QueryClient) => ({
  queryKey: ["library", "calibrationListInputs", "all-master-pages"] as const,
  queryFn: () => readAllPages((offset) => client.fetchQuery({ ...mastersPageQuery(offset), staleTime: 0 })),
})
/** Every hidden master (CAL-FR-16), all pages: the library lists hidden and shown masters together under `showHidden`, so the hidden ones are picked out here. */
export const allHiddenMastersQuery = (client: QueryClient) => ({
  queryKey: ["library", "calibrationListInputs", "hidden-master-pages"] as const,
  queryFn: async () => {
    const rows = await readAllPages((offset) => client.fetchQuery({ ...libraryQuery("calibrationListInputs", null, "master", null, true, offset, SESSION_PAGE), staleTime: 0 }))
    return rows.filter((row) => row.state.hidden)
  },
})
/** A session's Duplicates review: its verified duplicate groups, each with every copy (LIB-FR-22). */
export const sessionDuplicatesQuery = (sessionId: string) => libraryQuery("librarySessionDuplicates", sessionId)
export const admissionQuery = (sessionId: string) => libraryQuery("pixSessionIntake", sessionId)
export const rigQuery = (equipmentId: string) => libraryQuery("rigFiltersGet", equipmentId)
export const devicesQuery = () => libraryQuery("importDevicesList")
export const sourcesQuery = () => libraryQuery("importSourcesList")
export const importQuery = (importId: string) => libraryQuery("importStatus", importId)
/** The import states Home's Pending ingestions lists: a cleanly settled import waits on nothing. */
export const PENDING_IMPORT_STATES: ImportListState[] = ["running", "interrupted", "failed", "partial"]
export const importListQuery = (states: ImportListState[]) => libraryQuery("importList", states)
/** Home's dashboard for tonight; the library computes Tonight under Home's stored criteria (criteria.ts). */
export const dashboardQuery = () => libraryQuery("homeDashboard", {})
/** Home's calendar: `nights` nights from `firstNight` (site-local evening dates), computed by the library under Home's stored criteria (PLAN-FR-12). */
export const calendarQuery = (firstNight: string, nights: number) => libraryQuery("planningCalendar", { firstNight, nights })

/** The reads a session or import write can change, by command. */
const LIBRARY_READS: readonly LibraryCommand[] = [
  "homeDashboard",
  // The library criteria: a save or a conflict re-reads them, so the next save names the current revision.
  "planningLibraryCriteria",
  "planningCalendar",
  // The Targets list reads Home's stored criteria and the sessions' Targets, so either write moves its rows.
  "planningTargetRows",
  "libraryListSessions",
  "librarySessionsBrowse",
  "librarySessionFilterCounts",
  "librarySession",
  "librarySessionDuplicates",
  "pixSessionIntake",
  "libraryIssues",
  "libraryNewCaptures",
  "libraryListOperations",
  "calibrationNeeds",
  "calibrationListInputs",
  // Raw sets and what stands between each and the OS Trash: a Trash raws moves both.
  "calibrationProcesses",
  "calibrationRawsRetirement",
  // Hide's usage read: every version's Projects and pinned sessions, which any calibration write moves.
  "calibrationMasterUse",
  "calibrationTrashMasterReview",
  // A session's Calibration box: what matching offers each kind, and the inputs ranked above a pin.
  "calibrationCandidates",
  "calibrationBetterMatches",
  "projectList",
  // The Projects list's rows carry each open Project's Next action, which a session write moves as it moves Home's.
  "projectRows",
  "projectCandidates",
  // Add to Project computes its addition at the Project's and the session's revisions; a write moves them.
  "projectPreviewSessionAddition",
]

function isLibraryRead(key: QueryKey): boolean {
  return key[0] === "library" && LIBRARY_READS.includes(key[1] as LibraryCommand)
}

/** Refresh every read a session or import write can change. */
export function invalidateLibraryReads(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ predicate: (query) => isLibraryRead(query.queryKey) })
}

/**
 * Run one write and refresh the reads it changes once it settles with
 * success or `conflict`. The result passes through unchanged, so an
 * Action's runner reports success only for `{ ok: true }` and words the
 * failure itself.
 */
export async function homeWrite<T>(client: QueryClient, write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
  const result = await write()
  // A Start refused on a camera answer means the cameras changed since the review loaded: read it again. A source gone offline since the read is read again too.
  const stale = (e: { code: string; field?: unknown }) => e.code === "conflict" || e.code === "source_unavailable" || (e.code === "invalid_input" && e.field === "cameraChoice")
  if (result.ok || (result.failure.source === "library" && stale(result.failure.error))) await invalidateLibraryReads(client)
  return result
}

/**
 * Run one import write and re-read the import's durable status and the
 * import list once it settles with success or `conflict`: the reply is
 * never shown as the import's state. Any other failure keeps the read and
 * the user's draft.
 */
export async function importWrite<T>(client: QueryClient, importId: string, write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
  const result = await write()
  // A Start refused on a camera answer means the cameras changed since the review loaded: read it again.
  // A source found offline moved its availability epoch, so the preview now holds its kept files: read it again.
  const stale = (e: { code: string; field?: unknown }) => e.code === "conflict" || e.code === "source_unavailable" || (e.code === "invalid_input" && e.field === "cameraChoice")
  if (result.ok || (result.failure.source === "library" && stale(result.failure.error)))
    await Promise.all([client.invalidateQueries({ queryKey: importQuery(importId).queryKey }), client.invalidateQueries({ queryKey: libraryKey("importList") })])
  return result
}
