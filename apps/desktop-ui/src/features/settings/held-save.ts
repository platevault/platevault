/**
 * One retry design for every equipment dialog (PLAN-EQ-FR-06).
 *
 * - A write is held as sent: its submission id and the exact request, built
 *   once on the first Save over the record as the dialog last read it. While
 *   its reply may have been lost, Save sends that same request again with the
 *   same id, never one rebuilt from a later read, so the library answers a
 *   committed write with its recorded result and writes nothing.
 * - Once the write settles (success or `conflict`), the dialog reads the
 *   record again and merges three ways: the values it sent (after a success)
 *   or last read (after a conflict), the values saved now, and the values
 *   typed. A field the user left takes the saved value; a field the user
 *   changed keeps the typed value, and is a conflict when the saved value
 *   changed too, to another value.
 * - A failed read after a settled write keeps the typed values and the
 *   settled write, shows the read's error and reads again on the next Save;
 *   the dialog never closes on it.
 */
import { useRef } from "react"
import type { ActionResult, LibraryCommand } from "@/api/ipc"
import { isConflict, mayHaveCommitted } from "./queries"

/** The library's `conflict` answer, for a conflict the dialog finds itself after a settled write. */
export function conflictOf<T>(command: LibraryCommand, identity: string | null, currentRevision: number | null): ActionResult<T> {
  return {
    ok: false,
    failure: {
      source: "library",
      command,
      error: { code: "conflict", identity, scope: null, retry: "review", currentRevision, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] },
    },
  }
}

/**
 * The three-way merge of `typed` over `saved` from `base`: each field the
 * user left (typed as `base`) takes the saved value, each field the user
 * changed keeps the typed value. `conflicts` names the changed fields saved
 * since as another value; `edited` is true when the user changed any field.
 */
function threeWay<D>(base: D, saved: D, typed: D, fields: readonly (keyof D)[], same: (field: keyof D, a: D, b: D) => boolean) {
  const merged = { ...typed }
  const conflicts: (keyof D)[] = []
  for (const field of fields) {
    if (same(field, typed, base)) merged[field] = saved[field]
    else if (!same(field, saved, base) && !same(field, saved, typed)) conflicts.push(field)
  }
  return { merged, conflicts, edited: fields.some((field) => !same(field, typed, base)) }
}

/** What a dialog's held save needs: how to send a draft over the record as read, and how to read it again. */
export interface HeldSaveOps<D, At, T> {
  command: LibraryCommand
  fields: readonly (keyof D)[]
  same: (field: keyof D, a: D, b: D) => boolean
  /** The write for `draft` over `at`, built once and sent as-is with each id. */
  send: (draft: D, at: At) => (submissionId: string) => Promise<ActionResult<T>>
  /** The record as saved now, as a draft and its read; null once it is gone. */
  read: (at: At, reply: T | null) => Promise<ActionResult<{ draft: D; at: At } | null>>
  set: (draft: D) => void
}

/**
 * A dialog's save of one record, held as sent until it settles (see the
 * module comment). `initial` is the record as the dialog opened on it; later
 * reads of the page never change what a held write sends.
 */
export function useHeldSave<D, At, T>(initial: () => { draft: D; at: At }) {
  const seen = useRef<{ draft: D; at: At } | null>(null)
  seen.current ??= initial()
  const held = useRef<{ id: string; send: (submissionId: string) => Promise<ActionResult<T>>; sent: D } | null>(null)
  const unread = useRef<{ sent: D; result: ActionResult<T> } | null>(null)
  const save = async function save(typed: D, ops: HeldSaveOps<D, At, T>): Promise<ActionResult<T>> {
    let draft = typed
    for (;;) {
      const last = seen.current as { draft: D; at: At }
      let settled: { sent: D; result: ActionResult<T> }
      if (unread.current !== null) settled = unread.current
      else {
        const pending = held.current ?? { id: crypto.randomUUID(), send: ops.send(draft, last.at), sent: draft }
        const result = await pending.send(pending.id)
        if (mayHaveCommitted(result)) {
          held.current = pending
          return result
        }
        held.current = null
        if (!result.ok && !isConflict(result)) return result
        settled = { sent: pending.sent, result }
      }
      const { sent, result } = settled
      const fresh = await ops.read(last.at, result.ok ? result.data : null)
      if (!fresh.ok) {
        unread.current = settled
        return fresh
      }
      unread.current = null
      const base = result.ok ? sent : last.draft
      if (fresh.data === null) {
        const edited = ops.fields.some((field) => !ops.same(field, draft, base))
        return result.ok && !edited ? result : conflictOf(ops.command, null, 0)
      }
      const { merged, conflicts, edited } = threeWay(base, fresh.data.draft, draft, ops.fields, ops.same)
      seen.current = fresh.data
      ops.set(merged)
      if (!result.ok || !edited) return result
      if (conflicts.length > 0) return conflictOf(ops.command, null, null)
      // Edits made after the write was sent, with no conflict: saved as a new submit over the record as read now.
      draft = merged
    }
  }
  /** The record as a write of the dialog's own outside this save left it (an undo): the next save goes over it, with nothing held. */
  function reset(next: { draft: D; at: At }) {
    seen.current = next
    held.current = null
    unread.current = null
  }
  return Object.assign(save, { reset })
}
