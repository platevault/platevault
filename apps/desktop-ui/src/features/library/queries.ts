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
import { queryOptions, type QueryClient, type QueryKey } from "@tanstack/react-query"
import { type ActionResult, data, type ImportListState, type LibraryCommand, library, type SessionBrowseQuery, type SessionBrowse as SessionBrowseRead, type TrashedAsset_Serialize } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"

/** How many sessions one Sessions read lists; the page names the rest it does not show. */
export const SESSION_PAGE = 500

/** The Sessions filters the library computes (LIB-FR-17, LIB-FR-18), `null` for all light sessions. */
export type SessionFilter = "needs_target" | "not_in_any_project" | "needs_calibration" | "trashed"

export const locationsQuery = () => libraryQuery("libraryListLocations")
export const newCapturesQuery = () => libraryQuery("libraryNewCaptures")
/** One Captures location's last scan: `library_list_operations` lists newest first, so the first row is it. */
export const lastScanQuery = (locationId: string) => libraryQuery("libraryListOperations", locationId, 0, 1)
export const filterCountsQuery = () => libraryQuery("librarySessionFilterCounts")
/** One page of the Sessions read, `offset` sessions in. */
export const sessionsPageQuery = (filter: SessionFilter | null, offset: number) => libraryQuery("libraryListSessions", null, false, filter, offset, SESSION_PAGE)
export const sessionsQuery = (filter: SessionFilter | null) => sessionsPageQuery(filter, 0)
/** What one Sessions browse read narrows, sorts and groups by: everything but the page (EQB-FR-03). */
export type SessionsBrowse = Omit<SessionBrowseQuery, "offset" | "limit">
/** The Sessions page's one read (EQB-FR-16): its first page, the matched-set total, group totals and every facet count. */
export const sessionsBrowseQuery = (browse: SessionsBrowse) => libraryQuery("librarySessionsBrowse", { ...browse, offset: 0, limit: SESSION_PAGE })
/** Every page of `browse`, read until a short one: Pending work lists all of them. The total, groups and facets are the first page's, the same on every page. */
export const allSessionsBrowseQuery = (browse: SessionsBrowse) =>
  queryOptions({
    // A limit of MAX_SAFE_INTEGER keys "every page" apart from the first-page read.
    queryKey: libraryKey("librarySessionsBrowse", { ...browse, offset: 0, limit: Number.MAX_SAFE_INTEGER }),
    queryFn: async (): Promise<SessionBrowseRead> => {
      const first = await data(library.librarySessionsBrowse({ ...browse, offset: 0, limit: SESSION_PAGE }))
      const rows = [...first.rows]
      let last = first.rows.length
      while (last === SESSION_PAGE && rows.length < first.total) {
        const page = await data(library.librarySessionsBrowse({ ...browse, offset: rows.length, limit: SESSION_PAGE }))
        rows.push(...page.rows)
        last = page.rows.length
      }
      return { ...first, rows }
    },
  })
/** Every Trashed frame of one session (LIB-AC-19): the IPC pages by offset, so pages are read until one comes back short. */
export const trashedAssetsQuery = (sessionId: string) =>
  queryOptions({
    queryKey: libraryKey("libraryTrashedAssets", sessionId, 0, Number.MAX_SAFE_INTEGER),
    queryFn: async () => {
      const all: TrashedAsset_Serialize[] = []
      for (;;) {
        const page = await data(library.libraryTrashedAssets(sessionId, all.length, SESSION_PAGE))
        all.push(...page)
        if (page.length < SESSION_PAGE) return all
      }
    },
  })
/** Every session of `filter`, read page by page until a short page: Pending work counts all of them, so its list must hold all of them. */
export const allSessionsQuery = (filter: SessionFilter | null) =>
  queryOptions({
    // A limit of MAX_SAFE_INTEGER keys "every page" apart from the first-page read.
    queryKey: libraryKey("libraryListSessions", null, false, filter, 0, Number.MAX_SAFE_INTEGER),
    queryFn: async () => {
      const all: Awaited<ReturnType<typeof listPage>> = []
      for (;;) {
        const page = await listPage(filter, all.length)
        all.push(...page)
        if (page.length < SESSION_PAGE) return all
      }
    },
  })
const listPage = (filter: SessionFilter | null, offset: number) => data(library.libraryListSessions(null, false, filter, offset, SESSION_PAGE))
export const sessionQuery = (sessionId: string) => libraryQuery("librarySession", sessionId)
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
  // Home's criteria: a save or a conflict re-reads them, so the next save names the current revision.
  "planningHomeCriteria",
  "planningCalendar",
  // The Targets list reads Home's stored criteria and the sessions' Targets, so either write moves its rows.
  "planningTargetRows",
  "libraryListSessions",
  "librarySessionsBrowse",
  "librarySessionFilterCounts",
  "librarySession",
  "pixSessionIntake",
  "libraryIssues",
  "libraryNewCaptures",
  "libraryListOperations",
  "calibrationNeeds",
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
  // A Start refused on a camera answer means the cameras changed since the review loaded: read it again.
  const stale = (e: { code: string; field?: unknown }) => e.code === "conflict" || (e.code === "invalid_input" && e.field === "cameraChoice")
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
  const stale = (e: { code: string; field?: unknown }) => e.code === "conflict" || (e.code === "invalid_input" && e.field === "cameraChoice")
  if (result.ok || (result.failure.source === "library" && stale(result.failure.error)))
    await Promise.all([client.invalidateQueries({ queryKey: importQuery(importId).queryKey }), client.invalidateQueries({ queryKey: libraryKey("importList") })])
  return result
}
