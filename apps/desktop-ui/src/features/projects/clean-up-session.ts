/**
 * Clean up's review session (STO-FR-04, J27 S7): every way into the review starts a new session with its own id, and
 * a row is offered only once that session's own check of it passed.
 *
 * Ways in: opening the dialog, reopening it, returning to the Project, a remount, and any new verification of an open
 * review (Retry, a `conflict` re-read, a library event). The opening id is in the query key and the ids never repeat
 * for the life of the app, so no remount or cached read can reuse an earlier session's result. Each verification
 * stamps its own check id on its result, and the selection is keyed by it, so no tick outlives its check.
 *
 * Row states: `none` (no session, or a row from another session), `pending` (this session's check has not settled),
 * `checked_pass`, `checked_fail` (its check found the original changed or unreadable, or the read failed) and
 * `blocked` (no original on record: it always stays). Only `checked_pass` is selectable.
 */
import type { CleanUpEntry, CleanUpReview } from "@/api/ipc"

export type RowState = "none" | "pending" | "checked_pass" | "checked_fail" | "blocked"

/** One verification's result: the opening it ran for, its own check id and the review it returned. */
export interface Checked {
  opening: number
  check: number
  review: CleanUpReview
}

let last = 0
/** A new session or check id, never repeated while the app runs. */
export const nextSessionId = () => ++last

/** Where this opening's review stands: no session while closed, pending until its own check settles. */
export type ReviewSession =
  | { state: "none" }
  | { state: "pending"; opening: number }
  | { state: "failed"; opening: number }
  | { state: "checked"; opening: number; check: number; review: CleanUpReview }

/** The session an opening is in, from its read: any result from another opening, or one being re-verified, is not its own. */
export function reviewSession(opening: number | null, read: { data: Checked | undefined; isSuccess: boolean; isError: boolean; isFetching: boolean }): ReviewSession {
  if (opening === null) return { state: "none" }
  if (read.isFetching) return { state: "pending", opening }
  if (read.isError) return { state: "failed", opening }
  const data = read.data
  if (!read.isSuccess || !data || data.opening !== opening) return { state: "pending", opening }
  return { state: "checked", opening, check: data.check, review: data.review }
}

/** A placed copy or link with no original on record: Clean up would keep it, so it is never offered (J27 S7). A leftover the user adds needs none. */
export const refused = (e: CleanUpEntry) => e.kind.kind === "placed" && e.retainedOriginal.evidence === "missing"

/** A row's state in a session: only a row of this session's own review has a checked state. */
export function rowState(session: ReviewSession, entry: CleanUpEntry): RowState {
  if (session.state === "none") return "none"
  if (session.state === "pending") return "pending"
  if (session.state === "failed") return "checked_fail"
  if (!session.review.entries.includes(entry)) return "none"
  if (refused(entry)) return "blocked"
  return entry.action.action === "blocked" ? "checked_fail" : "checked_pass"
}

/** The one selectability rule: a row is ticked, selected all or sent only when its own check passed in this session. */
export const isSelectable = (session: ReviewSession, entry: CleanUpEntry) => rowState(session, entry) === "checked_pass"

/** The user's ticks, kept with the check they were made against; null keeps the review's own preselection. */
export interface Ticks {
  check: number
  ids: string[]
}

/** The rows selected now: the user's ticks only when made against this check, else this review's preselection. */
export function selectedIds(session: ReviewSession, ticks: Ticks | null, idOf: (e: CleanUpEntry) => string): string[] {
  if (session.state !== "checked") return []
  const offered = session.review.entries.filter((e) => isSelectable(session, e))
  const ids = ticks && ticks.check === session.check ? ticks.ids : offered.filter((e) => e.preselected).map(idOf)
  return ids.filter((id) => offered.some((e) => idOf(e) === id))
}
