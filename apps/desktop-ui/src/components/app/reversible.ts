/**
 * Reversible actions (spec 063 FR-029): a reversible action runs at once,
 * without a confirm dialog, and its Undo notice restores the state it
 * changed. An irreversible action keeps its `confirm` instead.
 *
 * `reversible()` declares such an action once for every area: the Undo runs
 * the action's inverse with what the write returned, so an inverse that
 * needs the write's answer (a Project's new revision) has it.
 */
import type { ActionResult, ErrorResponse } from "@/api/ipc"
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
const CHANGED_ELSEWHERE: ErrorResponse = { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] }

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
