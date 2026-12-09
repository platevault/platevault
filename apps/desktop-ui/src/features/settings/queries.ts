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

export const locationsQuery = () => libraryQuery("libraryListLocations")
/** Every location's scans, newest first: Activity's list. */
export const scansQuery = () => libraryQuery("libraryListOperations", null, 0, ACTIVITY_PAGE)
/** How many of a location's scans one page of `scanHistoryQuery` reads. */
export const SCAN_PAGE = 20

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

/** The location's root: a path with no components. */
export function isRootPath(path: NativePathWire): boolean {
  return pathParts(path).length === 0
}

/** True when a settled scan covered the whole location: its own scope, the root, is among the scopes it read or could not read. */
function isWholeScan(scan: ScanOperation): boolean {
  return scan.state !== "running" && [...scan.completeScopes, ...scan.incompleteScopes].some(isRootPath)
}

/**
 * One location's scans, newest first, back to and including its newest whole-location scan. A whole scan lists every
 * folder it could not read, so nothing older can still be unread; a folder a scoped scan could not read stays listed
 * however many scans follow it. Read in pages of `SCAN_PAGE` until that scan, or the end of the history.
 */
export const scanHistoryQuery = (locationId: string) => ({
  queryKey: [...libraryKey("libraryListOperations", locationId), "to-whole-scan"] as const,
  queryFn: async (): Promise<ScanOperation[]> => {
    const history: ScanOperation[] = []
    for (let offset = 0; ; offset += SCAN_PAGE) {
      const page = await data(library.libraryListOperations(locationId, offset, SCAN_PAGE))
      for (const scan of page) {
        history.push(scan)
        if (isWholeScan(scan)) return history
      }
      if (page.length < SCAN_PAGE) return history
    }
  },
})
export const rigsQuery = () => libraryQuery("libraryListRigFilters")
export const camerasQuery = () => libraryQuery("libraryListCameras")
export const workflowQuery = () => libraryQuery("workflowSettingsGet")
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
