/**
 * The Project area's library reads and writes (src/api).
 *
 * Every read is a `libraryQuery`, so a write invalidates the reads it
 * changes by command name. A Project's desired state (groups, sessions,
 * captures, View settings) advances one revision, `ProjectDesired.revision`
 * from `project_inputs`: every desired-state write echoes it, and the
 * library refuses a stale one with `conflict` (065 PRJ-FR-31, 066
 * VSEL-FR-21). `projectWrite` refreshes the Project's reads after a write
 * succeeds and after a `conflict`, so the next attempt reads the current
 * revision instead of repeating the stale one; any other failure keeps the
 * reads and the draft as they are.
 *
 * The header reads `project_list`'s plain summary; the full record comes
 * from `project_get` (`useProjectRecord`), which Edit… writes against. Only
 * the Projects list reads `project_rows`, whose open rows carry the pending
 * changes and Next action the library computes as Home does.
 */
import { type QueryClient, type QueryKey, useQuery } from "@tanstack/react-query"
import type { Messages } from "@/lib/i18n"
import { type ActionResult, type LibraryCommand, type Project, type ProjectSummary } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"

/** How many Projects one `project_list` or `project_rows` page reads: the list page and the header read the same page. */
export const PROJECT_PAGE = 1000

/** Every Project, open and closed, by name. */
export const projectsQuery = () => libraryQuery("projectList", null, true, 0, PROJECT_PAGE)
/** The Projects list's rows: every Project, each open one with its pending changes and Next action. */
export const projectRowsQuery = () => libraryQuery("projectRows", null, true, 0, PROJECT_PAGE)

export const inputsQuery = (projectId: string) => libraryQuery("projectInputs", projectId)
export const progressQuery = (projectId: string) => libraryQuery("projectProgress", projectId)
export const wrapUpStatusQuery = (projectId: string) => libraryQuery("projectWrapUpStatus", projectId)
export const closeStatusQuery = (projectId: string) => libraryQuery("projectCloseStatus", projectId)
export const closedSnapshotQuery = (projectId: string) => libraryQuery("projectClosedSnapshot", projectId)
export const applyPreviewQuery = (projectId: string) => libraryQuery("projectApplyPreview", projectId)
export const previousItemsQuery = (projectId: string) => libraryQuery("projectPreviousItems", projectId)
export const candidatesQuery = (projectId: string) => libraryQuery("projectCandidates", projectId)
export const rigQuery = (rigId: string) => libraryQuery("rigFiltersGet", rigId)
export const locationsQuery = () => libraryQuery("libraryListLocations")

/**
 * The reads a Project write can change, by command: the Project's own, the
 * lists and counts that say which sessions a Project holds, and the issues
 * (View (previous)/ to review, failed work).
 */
const PROJECT_READS: readonly LibraryCommand[] = [
  "projectCloseStatus",
  "projectList",
  "projectRows",
  "projectGet",
  "projectInputs",
  "projectSessionPicker",
  "projectProgress",
  "projectCandidates",
  "projectApplyPreview",
  "projectPreviousItems",
  "projectViewStatus",
  "projectWrapUpStatus",
  "projectClosedSnapshot",
  "projectCleanUpReview",
  "projectTrashReview",
  "projectWrapUpArchiveReview",
  "projectOutputList",
  "libraryListSessions",
  "librarySessionsBrowse",
  "librarySessionFilterCounts",
  "libraryIssues",
]

/** Refresh every read a Project write can change. */
export function invalidateProjectReads(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ predicate: (query) => isProjectRead(query.queryKey) })
}

function isProjectRead(key: QueryKey): boolean {
  return key[0] === "library" && PROJECT_READS.includes(key[1] as LibraryCommand)
}

/**
 * Run one Project write and refresh the reads it changes once it settles
 * with success or `conflict` (the reads are stale then). The result passes
 * through unchanged, so an Action's runner reports success only for
 * `{ ok: true }` and words the failure itself.
 */
export async function projectWrite<T>(client: QueryClient, write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
  const result = await write()
  if (result.ok || (result.failure.source === "library" && result.failure.error.code === "conflict")) await invalidateProjectReads(client)
  return result
}

/** One Project's header: what `project_list` says of it. */
export type ProjectHeader = ProjectSummary

/** What an open Project still lacks before Apply and suggestions work: a subject, then a rig (J20 S9). `null` when it has both. */
export function missingInputs(m: Messages, header: Pick<ProjectHeader, "subjects" | "rigCount">): string | null {
  return header.subjects.length === 0 ? m.project_subject_required() : header.rigCount === 0 ? m.project_rig_required() : null
}

/**
 * Why Apply cannot start, or null. One check for the header action and the Apply sheet, so every way in (header, URL) gives the same reason.
 * Sessions come first: a new Project with none needs them before anything else.
 * shortcut: no sessions blocks Apply even when an earlier Apply left links to clear; upgrade when the inputs read reports applied state.
 */
export function applyMissing(m: Messages, header: Pick<ProjectHeader, "subjects" | "rigCount">, sessionCount: number | undefined): string | null {
  return sessionCount === 0 ? m.project_apply_needs_sessions() : missingInputs(m, header)
}

/** A Closing, Closed or Archived Project is locked for good: no edit, no Apply, no Wrap up step (PRJ-FR-32). */
export function isLocked(lifecycle: ProjectSummary["lifecycle"]): boolean {
  return lifecycle !== "open"
}

/** The Project `projectId` from the list read; `undefined` while it loads, `null` when no Project has that id. */
export function useProjectHeader(projectId: string): { header: ProjectHeader | null | undefined; error: unknown; refetch: () => Promise<unknown> } {
  const list = useQuery(projectsQuery())
  const header = list.data ? (list.data.find((p) => p.id === projectId) ?? null) : undefined
  return { header, error: list.error, refetch: list.refetch }
}

/**
 * The full Project record (`project_get`, astro-plan-wre19.3): name, notes,
 * subjects with their Targets, rigs and goals at its revision. It reads
 * `unavailable` while the read is on its way and `failed` (with Retry) when
 * it didn't come back, so an edit that needs the record never writes
 * against a guessed one. The edits that
 * replace a whole list (goals, subjects, rigs) stay visibly unavailable
 * until their dialogs exist, whatever this returns.
 */
export type ProjectRecord = { state: "unavailable" } | { state: "failed"; retry: () => Promise<{ data?: unknown }> } | { state: "ready"; project: Project }

export function useProjectRecord(projectId: string): ProjectRecord {
  const read = useQuery(libraryQuery("projectGet", projectId))
  if (read.data) return { state: "ready", project: read.data }
  return read.error ? { state: "failed", retry: read.refetch } : { state: "unavailable" }
}

/** The key of every read of `command` for one Project. */
export function projectKey(command: LibraryCommand, projectId: string): QueryKey {
  return [...libraryKey(command), projectId]
}
