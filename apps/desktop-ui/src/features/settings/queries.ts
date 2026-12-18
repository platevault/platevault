/**
 * The Settings, setup and Activity reads and writes (src/api). The Rust
 * catalog and the library's settings are the truth: every section reads
 * them here and shows nothing it did not read.
 *
 * `settingsWrite` runs one write and, once it settles with success or
 * `conflict`, refreshes every library read: a setting reaches other areas
 * (a rig the Targets Fit, a location Home's ingestions), and a stale
 * revision means the read is old, so the next attempt names the current
 * one. Only mounted reads are read again. Any other failure keeps the reads
 * as they are, and the caller keeps the user's draft.
 */
import type { QueryClient } from "@tanstack/react-query"
import { data, library, type ActionResult, type NativePathWire, type ScanOperation } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"

/** How many durable operations one Activity read lists per kind; the page names the rest it does not show. */
export const ACTIVITY_PAGE = 200

/** Activity's feed of everything the library recorded as one operation: archives and transfers read here. A Project's feed holds only the rows that name it, cut by the library before the page is taken. */
export const activityFeedQuery = (projectId: string | null = null) => libraryQuery("activityListOperations", null, 0, ACTIVITY_PAGE, projectId)
/** The transfers and archives running now: a bounded read of running rows only, so it is the one Activity polls; the feed is read again only when this set changes. */
export const runningActivityQuery = () => ({ ...libraryQuery("activityRunningOperations"), refetchInterval: 3000 })
/** The stored default reminder lead time, at its own revision. */
export const reminderLeadTimeQuery = () => libraryQuery("planningReminderLeadTime")
/** Reminder subscriptions, the permission and the recorded deliveries, in one read. */
export const reminderStatusQuery = () => libraryQuery("planningReminderStatus", 0, ACTIVITY_PAGE)
export const locationsQuery = () => libraryQuery("libraryListLocations")
/** Home's dashboard: Activity's running-jobs view (`?running=1`) lists its `runningWork`. */
export const dashboardQuery = () => libraryQuery("homeDashboard", {})
/** Every location's scans, newest first: Activity's list. */
export const scansQuery = () => libraryQuery("libraryListOperations", null, 0, ACTIVITY_PAGE)
/** Every location's frame count and footprint (LIB-FR-21), one read for the table. */
export const footprintsQuery = () => libraryQuery("libraryLocationFootprints")

/** A path's components as the library splits them (`components` in the catalog): `/` on Unix, `/` and `\` on Windows; empty and `.` parts dropped. */
export function pathParts(path: NativePathWire): string[] {
  const separators = path.encoding === "unix-bytes" ? [0x2f] : [0x2f, 0x5c]
  const parts: string[] = []
  let part: number[] = []
  for (const unit of [...path.payload, separators[0]!]) {
    if (separators.includes(unit)) {
      if (part.length > 0 && !(part.length === 1 && part[0] === 0x2e)) parts.push(part.join(","))
      part = []
    } else part.push(unit)
  }
  return parts
}

/** A scope's identity: its encoding and native components. Display text is never identity (two names can display alike). */
export function scopeKey(scope: NativePathWire): string {
  return `${scope.encoding}:${pathParts(scope).join("/")}`
}

/** One location's newest scan and the folders no finished scan has read since they failed. */
export interface ScanHistory {
  latest: ScanOperation | null
  /** Unread folders, newest failure first; the root is left out, as Rescan scans it (`library_unread_scopes`). */
  unread: NativePathWire[]
}

/**
 * One location's newest scan and its unread folders, both read from the library. Keyed under
 * `libraryListOperations`, so a refresh of a location's scans reads its unread folders again too.
 */
export const scanHistoryQuery = (locationId: string) => ({
  queryKey: [...libraryKey("libraryListOperations", locationId), "unread"] as const,
  queryFn: async (): Promise<ScanHistory> => {
    const [page, unread] = await Promise.all([data(library.libraryListOperations(locationId, 0, 1)), data(library.libraryUnreadScopes(locationId))])
    return { latest: page[0] ?? null, unread }
  },
})
export const rigsQuery = () => libraryQuery("libraryListRigFilters")
export const camerasQuery = () => libraryQuery("libraryListCameras")
export const workflowQuery = () => libraryQuery("workflowSettingsGet")
export const libraryCriteriaQuery = () => libraryQuery("planningLibraryCriteria")
export const namingQuery = () => libraryQuery("namingGet")
export const lookupQuery = () => libraryQuery("lookupProviderGet")
export const sitesQuery = () => libraryQuery("planningListSites")
export const goalTemplatesQuery = () => libraryQuery("goalTemplateList")
export const profilesQuery = () => libraryQuery("prepareProfiles")
export const measurementRunsQuery = () => libraryQuery("pixListMeasurementRuns", 0, ACTIVITY_PAGE)
export const adoptionsQuery = () => libraryQuery("calibrationListAdoptions", null, 0, ACTIVITY_PAGE)

/** Refresh every mounted library read. */
export function invalidateSettingsReads(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ queryKey: ["library"] })
}

/** True for the library's stale-revision answer. */
export function isConflict(result: ActionResult<unknown>): boolean {
  return !result.ok && result.failure.source === "library" && result.failure.error.code === "conflict"
}

/**
 * True for a failed write that may have committed: its reply was lost (an
 * IPC failure) or the library could not tell (`persistence_failure`). Any
 * other refusal wrote nothing.
 */
export function mayHaveCommitted(result: ActionResult<unknown>): boolean {
  return !result.ok && (result.failure.source === "ipc" || result.failure.error.code === "persistence_failure")
}

/**
 * Run one settings write and refresh the reads once it settles with success
 * or `conflict`. The result passes through unchanged, so an Action's runner
 * or a dialog reports success only for `{ ok: true }` and keeps the draft
 * otherwise.
 */
export async function settingsWrite<T>(client: QueryClient, write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
  const result = await write()
  if (result.ok || isConflict(result)) await invalidateSettingsReads(client)
  return result
}
