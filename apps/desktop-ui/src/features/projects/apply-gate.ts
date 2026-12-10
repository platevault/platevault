/**
 * The Apply sheet's gate on its change list (J21 S9, J25 S5): a pure state
 * machine over the reads that may enable Apply.
 *
 * The sheet issues its own read on open, and on each Retry, Show latest or
 * refresh, with a new token. Only the result carrying the current token moves
 * the gate. A background or View refresh may supply rows too, but only one
 * that started after the latest issue: a read already in flight then (the
 * View's) is never counted, whenever it resolves. Apply is possible only in `ready`; Retry is offered
 * only in `failed`.
 */
import type { ProjectInputs_Serialize } from "@/api/ipc"

export type GatePhase =
  | { phase: "opening" }
  | { phase: "loading"; token: number }
  | { phase: "ready"; token: number; rows: ProjectInputs_Serialize }
  | { phase: "failed"; token: number; error: unknown }

/** The phase, and whether a shared-query read started after the open is in flight. */
export type Gate = GatePhase & { background: boolean }

export type GateEvent =
  /** The sheet opened: nothing read yet, and no background read counts. */
  | { type: "open" }
  /** The sheet issued its own read with this token. */
  | { type: "issue"; token: number }
  /** The sheet's own read with this token finished. */
  | { type: "result"; token: number; ok: true; rows: ProjectInputs_Serialize }
  | { type: "result"; token: number; ok: false; error: unknown }
  /** A shared-query read started (the View's or a refresh). */
  | { type: "background-start" }
  /** A shared-query read finished. */
  | { type: "background-success"; rows: ProjectInputs_Serialize }
  | { type: "background-error" }

export const openGate: Gate = { phase: "opening", background: false }

export function gateReducer(gate: Gate, event: GateEvent): Gate {
  switch (event.type) {
    case "open":
      return openGate
    case "issue":
      // A new read supersedes every read started before it: none of them may enable Apply.
      return { phase: "loading", token: event.token, background: false }
    case "result":
      if (gate.phase === "opening" || gate.token !== event.token) return gate
      return event.ok
        ? { phase: "ready", token: gate.token, rows: event.rows, background: gate.background }
        : { phase: "failed", token: gate.token, error: event.error, background: gate.background }
    case "background-start":
      return gate.background ? gate : { ...gate, background: true }
    case "background-success":
      // Only a read that started after the open, and once the sheet has its own read out.
      if (!gate.background || gate.phase === "opening") return { ...gate, background: false }
      return { phase: "ready", token: gate.token, rows: event.rows, background: false }
    case "background-error":
      return gate.background ? { ...gate, background: false } : gate
  }
}

/** Apply may run only on a change list read after the sheet opened. */
export const canApply = (gate: Gate) => gate.phase === "ready"
/** Retry is offered only while the sheet's change list could not be read. */
export const canRetry = (gate: Gate) => gate.phase === "failed"
