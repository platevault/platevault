/**
 * Reversible actions (spec 063 FR-029): a reversible action runs at once,
 * without a confirm dialog, and its Undo notice restores the state it
 * changed. An irreversible action keeps its `confirm` instead.
 *
 * `reversible()` declares such an action once for every area: the Undo runs
 * the action's inverse with what the write returned, so an inverse that
 * needs the write's answer (a Project's new revision) has it.
 */
import type { ActionResult } from "@/api/ipc"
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
