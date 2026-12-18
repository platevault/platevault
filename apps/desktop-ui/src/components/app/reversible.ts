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
import type { LibraryCommand } from "@/api/ipc"

/** What Undo shows and runs, for an action whose inverse needs only what the write returned (a revision-checked write). */
export interface Reverse<T> {
  message: string
  run: (data: T) => RunOutcome
  /** Whether the write changed anything; one that changed nothing offers no Undo. Absent: it did. */
  changed?: (data: T) => boolean
  /** Re-reads the state the inverse touches, when the inverse does not succeed (`QuickUndo.reread`). */
  reread: () => Promise<void>
}

/**
 * What Undo shows and runs for an action that changes state: compare-and-restore.
 * Undo restores only while the state still equals what the action left, and awaits the durable write.
 */
export interface Guarded<T, S> {
  message: string
  /** The library command the action writes, named in the refusal when a later change is found. */
  command: LibraryCommand
  /** Reads every field the action writes, fresh from the library. It is read before the write and when Undo runs. */
  read: () => Promise<ActionResult<S>>
  /**
   * The state the action left, taken from the write's own answer and the state it read first, never from a later read:
   * a change another window makes right after the write must not count as part of what this action left.
   */
  after: (data: T, before: S) => S
  /** Puts `before` back, conditional on `after` wherever the library can check it; resolves once the write is durable. */
  restore: (before: S, after: S, data: T) => Promise<ActionResult<unknown>>
  /** Whether the action changed anything (default: `before` differs from `after`); a write that reports it changed nothing offers no Undo. */
  changed?: (data: T, before: S, after: S) => boolean
  reread: () => Promise<void>
}

/** Structural equality of two states: primitives, arrays and plain objects. */
export function sameState(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  const left = a as Record<string, unknown>
  const right = b as Record<string, unknown>
  const keys = Object.keys(left)
  return keys.length === Object.keys(right).length && keys.every((key) => Object.hasOwn(right, key) && sameState(left[key], right[key]))
}

/** The refusal when the state is no longer what the action left: something else changed it, so Undo writes nothing. */
function stale<T>(command: LibraryCommand): ActionResult<T> {
  return {
    ok: false,
    failure: {
      source: "library",
      command,
      error: { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] },
    },
  }
}

function isGuarded<T, S>(reverse: Reverse<T> | Guarded<T, S>): reverse is Guarded<T, S> {
  return "read" in reverse
}

interface Receipt<T, S> {
  before: S
  after: S
  data: T
}

/**
 * The action that runs `write` at once and offers Undo once it succeeds
 * (`QuickAction` one-click in actions.tsx). Open page keeps it as declared:
 * it still runs at once, without a confirm.
 *
 * One rule for every action that changes state (`Guarded`): the action reads the state it changes before the
 * write and takes the state it left from the write's own answer; Undo reads the state again and restores
 * `before` only while it still equals that, else it refuses and writes nothing. A later save, or any other change, therefore wins over Undo. The Undo's write
 * is awaited, so the notice never reports success before it is persisted.
 */
export function reversible<T, S>(action: Omit<Action, "run" | "confirm" | "quick">, write: (before: S) => Promise<ActionResult<T>>, reverse: Guarded<T, S>): Action
export function reversible<T>(action: Omit<Action, "run" | "confirm" | "quick">, write: () => Promise<ActionResult<T>>, reverse: Reverse<T>): Action
export function reversible<T, S>(action: Omit<Action, "run" | "confirm" | "quick">, write: (before: S) => Promise<ActionResult<T>>, reverse: Reverse<T> | Guarded<T, S>): Action {
  // The runner asks for the Undo just before `run`, so each run fills the box its own notice reads.
  let box: { receipt?: Receipt<T, S> } = {}
  return {
    ...action,
    run: async () => {
      const mine = box
      if (!isGuarded(reverse)) {
        const result = await (write as () => Promise<ActionResult<T>>)()
        if (result.ok) mine.receipt = { before: undefined as S, after: undefined as S, data: result.data }
        return result
      }
      const before = await reverse.read()
      if (!before.ok) return before
      const result = await write(before.data)
      if (!result.ok) return result
      mine.receipt = { before: before.data, after: reverse.after(result.data, before.data), data: result.data }
      return result
    },
    quick: {
      oneClick: {
        undo: () => {
          const mine: { receipt?: Receipt<T, S> } = {}
          box = mine
          return {
            message: reverse.message,
            run: async () => {
              const receipt = mine.receipt
              if (receipt === undefined) return undefined
              if (!isGuarded(reverse)) return reverse.run(receipt.data)
              const now = await reverse.read()
              if (!now.ok) return now
              if (!sameState(now.data, receipt.after)) return stale(reverse.command)
              return reverse.restore(receipt.before, receipt.after, receipt.data)
            },
            offered: () => {
              const receipt = mine.receipt
              if (receipt === undefined) return false
              if (!isGuarded(reverse)) return reverse.changed?.(receipt.data) ?? true
              return reverse.changed?.(receipt.data, receipt.before, receipt.after) ?? !sameState(receipt.before, receipt.after)
            },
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
