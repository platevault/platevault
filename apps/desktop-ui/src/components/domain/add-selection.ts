/**
 * The one selection model for adding sessions to a Project (PRJ-FR-19,
 * VSEL-AC-16), shared by Add to Project on a Target, on the Sessions page and
 * through New Project…. It is a state machine over two parts:
 *
 * - what the model owns (`AddModel`): the chosen sessions, keyed by session
 *   id, the phase of the write, and whether a re-read is still owed. Only the
 *   user changes the chosen set. Switching the destination never clears it.
 * - what the caller reads now (`AddFacts`): whether the destination (the
 *   Project, and on a Target the Target) is present, and each chosen
 *   session's latest read.
 *
 * `addState` derives one of:
 *
 * - `selecting`: nothing chosen.
 * - `rereading`: a chosen read is unsettled, or the reads disagree on the
 *   Project revision and a re-read is owed (`reread: true`: the caller fires
 *   it once and sends `reread`).
 * - `blocked`: no destination, a chosen session unavailable (offline, gone,
 *   on another Target, no Target), a failed read, or reads that still
 *   disagree after their re-read.
 * - `ready`: every chosen session available, all at one Project revision,
 *   and the destination present. Submit starts only from here, and the
 *   caller checks it again inside the submit against the latest facts.
 * - `submitting`, `done`: the write in flight, and its success.
 *
 * Each distinct revision disagreement is re-read once, coalesced (the same
 * disagreement again is not re-read) and capped at `MAX_REREADS` per window;
 * a settled, consistent `ready`, a change of the chosen set or destination,
 * and a write open a new window. So each new mismatch recovers, while one
 * that persists, or a Project that changes on every read, stops blocked with
 * Refresh instead of looping.
 */
import { useEffect, useReducer, useRef } from "react"

/** A chosen session's latest read: `reading` while there is none or it is being read again. */
export type SelectionRead = { available: boolean; revision: number } | "reading" | "failed"

export type Chosen = { id: string; label: string }

export type Phase = "selecting" | "submitting" | "done"

export interface AddModel {
  /** The chosen sessions in the order the user chose them, one per id. */
  chosen: readonly Chosen[]
  phase: Phase
  /** A re-read is owed for the next revision disagreement. */
  armed: boolean
  /** The disagreement the last automatic re-read was for, and how many ran since the window opened. */
  spent: string | null
  rereads: number
}

/** Automatic re-reads in one window (between consistent results or user changes): a Project that changes on every read stops here, with Refresh. */
export const MAX_REREADS = 3

export type AddEvent =
  | { type: "choose"; chosen: readonly Chosen[] }
  | { type: "destination" }
  | { type: "reread"; mismatch: string }
  | { type: "consistent" }
  | { type: "submit" }
  | { type: "submitted"; ok: boolean }
  | { type: "reset" }

export const initialAddModel = (): AddModel => ({ chosen: [], phase: "selecting", armed: true, spent: null, rereads: 0 })

/** A fresh window: one re-read owed again. */
const rearm = (model: AddModel): AddModel => ({ ...model, armed: true, spent: null, rereads: 0 })

export function addReducer(model: AddModel, event: AddEvent): AddModel {
  switch (event.type) {
    case "choose": {
      const seen = new Set<string>()
      const chosen = event.chosen.filter((c) => !seen.has(c.id) && seen.add(c.id))
      return rearm({ ...model, chosen })
    }
    case "destination":
      return rearm(model)
    case "reread":
      // Coalesced: the same disagreement is re-read once.
      return model.spent === event.mismatch ? model : { ...model, armed: false, spent: event.mismatch, rereads: model.rereads + 1 }
    case "consistent":
      return model.armed ? model : rearm(model)
    case "submit":
      return model.phase === "selecting" ? { ...model, phase: "submitting" } : model
    case "submitted":
      // A write re-arms: its refresh may disagree again.
      return rearm({ ...model, phase: event.ok ? "done" : "selecting" })
    case "reset":
      return initialAddModel()
  }
}

export type BlockedReason = "destination" | "unavailable" | "failed" | "mixed"

export type AddState =
  | { state: "selecting" }
  | { state: "rereading"; reread: false }
  | { state: "rereading"; reread: true; mismatch: string }
  | { state: "blocked"; reason: BlockedReason; ids: string[] }
  | { state: "ready"; revision: number }
  | { state: "submitting" }
  | { state: "done" }

export interface AddFacts {
  /** The destination exists now: the Project (or the created one), and on a Target its Target. */
  destination: boolean
  readOf: (id: string) => SelectionRead
}

export function addState(model: AddModel, facts: AddFacts): AddState {
  if (model.phase === "submitting") return { state: "submitting" }
  if (model.phase === "done") return { state: "done" }
  if (model.chosen.length === 0) return { state: "selecting" }
  if (!facts.destination) return { state: "blocked", reason: "destination", ids: [] }
  const reads = model.chosen.map(({ id }) => [id, facts.readOf(id)] as const)
  const settled = reads.flatMap(([id, read]) => (typeof read === "object" ? [[id, read] as const] : []))
  const unavailable = settled.flatMap(([id, read]) => (read.available ? [] : [id]))
  if (unavailable.length > 0) return { state: "blocked", reason: "unavailable", ids: unavailable }
  if (reads.some(([, read]) => read === "reading")) return { state: "rereading", reread: false }
  const failed = reads.flatMap(([id, read]) => (read === "failed" ? [id] : []))
  if (failed.length > 0) return { state: "blocked", reason: "failed", ids: failed }
  const revisions = new Set(settled.map(([, read]) => read.revision))
  if (revisions.size > 1) {
    // Each distinct disagreement is re-read once, at most MAX_REREADS per window; the same one again, or past the cap, is blocked with Refresh.
    const mismatch = JSON.stringify(settled.map(([id, read]) => [id, read.revision]))
    return mismatch !== model.spent && model.rereads < MAX_REREADS ? { state: "rereading", reread: true, mismatch } : { state: "blocked", reason: "mixed", ids: [] }
  }
  return { state: "ready", revision: settled[0]![1].revision }
}

/**
 * The model for one open dialog, reset when it opens. `useAddState` derives
 * its state from the latest reads.
 */
export function useAddModel(open: boolean) {
  const [model, dispatch] = useReducer(addReducer, undefined, initialAddModel)
  useEffect(() => {
    if (open) dispatch({ type: "reset" })
  }, [open])
  return { model, dispatch }
}

/**
 * The state of `model` on `facts`, with the owed re-read fired once per
 * mismatch (`reread`) and the model re-armed on a consistent result. `latest`
 * holds the state of the last render, for the submit's own re-check.
 */
export function useAddState(model: AddModel, dispatch: (event: AddEvent) => void, facts: AddFacts, reread: () => void) {
  const state = addState(model, facts)
  const latest = useRef(state)
  latest.current = state
  const owed = state.state === "rereading" && state.reread ? state.mismatch : null
  const consistent = state.state === "ready" && !model.armed
  const fire = useRef(reread)
  fire.current = reread
  useEffect(() => {
    if (owed !== null) {
      dispatch({ type: "reread", mismatch: owed })
      fire.current()
    }
    if (consistent) dispatch({ type: "consistent" })
  }, [owed, consistent, dispatch])
  return { state, latest }
}
