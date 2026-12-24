/**
 * Reversible actions (spec 063 FR-029): a reversible action runs at once,
 * without a confirm dialog, and its Undo notice restores the state it
 * changed. An irreversible action keeps its `confirm` instead.
 *
 * `reversible()` declares such an action once for every area: the Undo runs
 * the action's inverse with what the write returned, so an inverse that
 * needs the write's answer (a Project's new revision) has it.
 *
 * `undoable()` is the one rule for an action whose write answers an Undo
 * token (`UndoToken`): the backend wrote the new values and kept the values
 * they replaced, read in that same transaction, under the token. Undo hands
 * the token back (`libraryUndo`): the backend restores every replaced value
 * in one transaction while the entity is still at the version the action
 * left, or refuses it as stale and changes nothing. This module never reads,
 * computes or supplies a before-image.
 */
import type { ActionResult, ErrorResponse, UndoToken } from "@/api/ipc"
import { library } from "@/api/ipc"
import type { Action } from "./contracts"
import type { RunOutcome } from "./run-result"

/** What Undo shows and runs: the outcome the notice names, and the inverse of the write. */
export interface Reverse<T> {
  message: string
  run: (data: T) => RunOutcome
  /** Whether the write changed anything; one that changed nothing offers no Undo. Absent: it did. */
  changed?: (data: T) => boolean
  /** Re-reads the state the inverse touches, when the inverse does not succeed (`QuickUndo.reread`). */
  reread: () => Promise<void>
}

/** What an `undoable()` action's notice shows and re-reads. */
export interface Undo {
  message: string
  /** Re-reads what the action and its Undo change, after the Undo answers. */
  reread: () => Promise<void>
  /** Sends the token (default `libraryUndo`); a store that queues its own writes sends it in their order. */
  send?: (token: UndoToken) => Promise<ActionResult<unknown>>
}

/**
 * The action that runs `write` at once and offers Undo with the token it answered (none when it changed nothing).
 * Undo sends only the token; the backend decides whether it still applies.
 */
export function undoable(action: Omit<Action, "run" | "confirm" | "quick">, write: () => Promise<ActionResult<UndoToken | null>>, undo: Undo): Action {
  return reversible(action, write, {
    message: undo.message,
    changed: (token) => token !== null,
    run: async (token) => {
      if (token === null) return undefined
      const result = await (undo.send ?? library.libraryUndo)(token)
      if (!result.ok) return afterUndo(result, undo.reread)
      await undo.reread()
      return result
    },
    reread: undo.reread,
  })
}

/**
 * The action that runs `write` at once and offers Undo once it succeeds
 * (`QuickAction` one-click in actions.tsx). Open page keeps it as declared:
 * it still runs at once, without a confirm.
 */
export function reversible<T>(action: Omit<Action, "run" | "confirm" | "quick">, write: () => Promise<ActionResult<T>>, reverse: Reverse<T>): Action {
  // The runner asks for the Undo just before `run`, so each run fills the box its own notice reads.
  let box: { data?: T } = {}
  return {
    ...action,
    run: async () => {
      const mine = box
      const result = await write()
      if (result.ok) mine.data = result.data
      return result
    },
    quick: {
      oneClick: {
        undo: () => {
          const mine: { data?: T } = {}
          box = mine
          return {
            message: reverse.message,
            run: () => (mine.data === undefined ? undefined : reverse.run(mine.data)),
            offered: () => mine.data !== undefined && (reverse.changed?.(mine.data) ?? true),
            reread: reverse.reread,
          }
        },
      },
      openPage: "keep",
    },
  }
}

/** What the library holds is unknown after a lost reply: "changed elsewhere, review it", never "Retry" (the Undo notice is gone). */
const CHANGED_ELSEWHERE: ErrorResponse = { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }

/**
 * An Undo's write answer for the notice. A lost reply (the library was unreachable) may still have committed, so the
 * affected state is read again first and the notice says the record may have changed instead of offering a Retry.
 */
export async function afterUndo<T>(result: ActionResult<T>, reread: () => Promise<unknown>): Promise<ActionResult<T>> {
  if (result.ok) return result
  // The notice does not wait for the re-read, and a failed re-read does not hide the Undo's own answer.
  void Promise.resolve(reread()).catch((error: unknown) => console.warn("Undo re-read failed", error))
  return result.failure.source === "ipc" ? { ok: false, failure: { source: "library", command: result.failure.command, error: CHANGED_ELSEWHERE } } : result
}
