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
import { useRef } from "react"
import { data, library, type ActionResult, type NativePathWire, type ScanOperation } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"

/** How many durable operations one Activity read lists per kind; the page names the rest it does not show. */
export const ACTIVITY_PAGE = 200

export const locationsQuery = () => libraryQuery("libraryListLocations")
/** Every location's scans, newest first: Activity's list. */
export const scansQuery = () => libraryQuery("libraryListOperations", null, 0, ACTIVITY_PAGE)
/** How many of a location's scans one page of `scanHistoryQuery` reads. */
export const SCAN_PAGE = 20
/**
 * The most pages `scanHistoryQuery` reads for one location, so opening Settings costs a fixed number of reads
 * however long the history is. Past it the read says older results were not checked.
 * shortcut: replays history in the UI; replace with the backend's per-scope status (astro_plan-1v86f).
 */
export const SCAN_HISTORY_PAGES = 5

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

/** A scope's identity: its encoding and native components. Display text is never identity (two names can display alike). */
export function scopeKey(scope: NativePathWire): string {
  return `${scope.encoding}:${pathParts(scope).join("/")}`
}

/** True when `done` is `scope` itself, the location's root, or a folder above `scope`, compared by native components. */
function covers(done: NativePathWire, scope: NativePathWire): boolean {
  if (isRootPath(done)) return true
  if (done.encoding !== scope.encoding) return false
  const [above, below] = [pathParts(done), pathParts(scope)]
  return above.length <= below.length && above.every((part, index) => part === below[index])
}

/** True for a scan that finished reading: only its complete scopes were read. A failed or cancelled scan read nothing for sure. */
function finished(scan: ScanOperation): boolean {
  return scan.state === "completed" || scan.state === "partial"
}

/** One location's scan history, folded: its newest scan and the folders no finished scan has read since they failed. */
export interface ScanHistory {
  latest: ScanOperation | null
  /** Unread folders, newest failure first; the root is left out, as Rescan scans it. */
  unread: NativePathWire[]
  /** How many scans were read. */
  checked: number
  /** True when older scans were left unread, so an older failure may be missing from `unread`. */
  truncated: boolean
}

/**
 * Folds scans given newest first. A folder is unread when a scan could not read it and no newer finished scan read
 * it or a folder above it, without error on the way. A finished scan that read the root with no failure covers everything older, so the fold is then done.
 */
export function scanFold() {
  /** Each finished scan's read scopes, with the scan's own failed scopes: those and everything below them were not read. */
  const cleared: { scopes: NativePathWire[]; failed: NativePathWire[] }[] = []
  const unread = new Map<string, NativePathWire>()
  let done = false
  const isRead = (scope: NativePathWire) =>
    cleared.some((c) => c.scopes.some((s) => covers(s, scope)) && !c.failed.some((f) => covers(f, scope)))
  return {
    get done() {
      return done
    },
    add(scan: ScanOperation) {
      if (done || scan.state === "running") return
      for (const scope of scan.incompleteScopes) {
        const key = scopeKey(scope)
        if (!unread.has(key) && !isRead(scope)) unread.set(key, scope)
      }
      if (!finished(scan)) return
      cleared.push({ scopes: scan.completeScopes, failed: scan.incompleteScopes })
      // Only a scan that read the root and failed nowhere covers everything older.
      done = scan.incompleteScopes.length === 0 && scan.completeScopes.some(isRootPath)
    },
    unread: () => [...unread.values()].filter((scope) => !isRootPath(scope)),
  }
}

/**
 * One location's scans, folded newest first (`scanFold`), in pages of `SCAN_PAGE`, until a finished whole-location
 * scan, the end of the history, or `SCAN_HISTORY_PAGES` pages. Only the fold is kept, never the records.
 */
export const scanHistoryQuery = (locationId: string) => ({
  queryKey: [...libraryKey("libraryListOperations", locationId), "folded"] as const,
  queryFn: async (): Promise<ScanHistory> => {
    const fold = scanFold()
    let latest: ScanOperation | null = null
    let checked = 0
    for (let pageIndex = 0; pageIndex < SCAN_HISTORY_PAGES; pageIndex++) {
      const page = await data(library.libraryListOperations(locationId, pageIndex * SCAN_PAGE, SCAN_PAGE))
      latest ??= page[0] ?? null
      for (const scan of page) {
        fold.add(scan)
        checked += 1
        if (fold.done) return { latest, unread: fold.unread(), checked, truncated: false }
      }
      if (page.length < SCAN_PAGE) return { latest, unread: fold.unread(), checked, truncated: false }
    }
    return { latest, unread: fold.unread(), checked, truncated: true }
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
 * True for a failed write that may have committed: its reply was lost (an
 * IPC failure) or the library could not tell (`persistence_failure`). Any
 * other refusal wrote nothing.
 */
export function mayHaveCommitted(result: ActionResult<unknown>): boolean {
  return !result.ok && (result.failure.source === "ipc" || result.failure.error.code === "persistence_failure")
}

/**
 * One submission id per user submit (PLAN-EQ-FR-06): minted for a new
 * request and sent again while the same request is retried after a failure
 * that may have committed, so the library answers a committed save with its
 * recorded result and writes nothing. A changed request, a success or a
 * refusal that wrote nothing starts a new submit.
 */
export function useSubmission() {
  const held = useRef<{ request: string; id: string } | null>(null)
  return async function submit<T>(request: unknown, send: (submissionId: string) => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
    const key = JSON.stringify(request)
    const id = held.current?.request === key ? held.current.id : crypto.randomUUID()
    const result = await send(id)
    held.current = mayHaveCommitted(result) ? { request: key, id } : null
    return result
  }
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
