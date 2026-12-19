/**
 * The one selection model for adding sessions to a Project (PRJ-FR-19,
 * VSEL-AC-16), shared by Add to Project on a Target, on the Sessions page and
 * through New Project…: the selection is the exact set of session IDs the
 * user chose. No read ever narrows or widens it; only the user changes it.
 *
 * - `subject`: nothing chosen. On a Target that adds the Target alone.
 * - `unavailable`: a chosen session is not available in its latest read (no
 *   longer listed, offline, moved to another Target, no Target). Add and
 *   Retry stay blocked until the user changes the selection.
 * - `reading`: a chosen session has no settled read yet.
 * - `mixed`: the reads carry more than one Project revision; the caller
 *   re-reads them, so Add never sends a revision another read contradicts.
 * - `ready`: every chosen session is available, all at one Project revision.
 */

/** A chosen session's latest read: `undefined` while there is none, or while it is being read again. */
export type SelectionRead = { available: boolean; revision: number } | undefined

export type AddSelection =
  | { state: "subject" }
  | { state: "unavailable"; ids: string[] }
  | { state: "reading" }
  | { state: "mixed" }
  | { state: "ready"; revision: number }

export function addSelection(chosen: readonly string[], readOf: (id: string) => SelectionRead): AddSelection {
  if (chosen.length === 0) return { state: "subject" }
  const reads = chosen.map((id) => [id, readOf(id)] as const)
  const ids = reads.flatMap(([id, read]) => (read && !read.available ? [id] : []))
  if (ids.length > 0) return { state: "unavailable", ids }
  if (reads.some(([, read]) => read === undefined)) return { state: "reading" }
  const revisions = new Set(reads.map(([, read]) => read!.revision))
  if (revisions.size > 1) return { state: "mixed" }
  return { state: "ready", revision: reads[0]![1]!.revision }
}
