/**
 * The run-result contract every action host shares (src/api/ipc.ts module
 * header). An `Action.run`, a dialog commit and a settings write return the
 * library call's `ActionResult` unchanged, or nothing for a local action. A
 * host reports success only for `{ ok: true }` or no result, keeps the draft
 * on a failure, and words the failure from the message catalogue by its code:
 * no English crosses IPC.
 *
 * How a host shows a failure follows the library's `retry` hint
 * (`failureRoute`):
 * - `retry`: the same call may succeed again. A dialog stays open with the
 *   error and its action; beside a trigger, an ActionError offers Retry.
 * - `review`: something changed (a stale revision). The dialog closes and the
 *   error names what to review; no Retry.
 * - `refused`: a rule refused the call and no data was saved. The dialog
 *   closes and a Refusal shows beside the trigger.
 */
import { type ActionResult, type ErrorResponse, failureOf, type LibraryErrorCode, type LibraryFailure } from "@/api/ipc"
import type { Messages } from "@/lib/i18n"

/** What a run returns: the library call's result unchanged, or nothing for a local action. */
export type RunResult = ActionResult<unknown> | void

/** A run's return value, synchronous or not. */
export type RunOutcome = RunResult | Promise<RunResult>

/** Why a run did not succeed: the library's failure, or a run that rejected instead of resolving its result. */
export type RunFailure = LibraryFailure | { source: "rejected"; detail: string }

/** A run once it settled: success, or the failure to show. */
export type Settled = { ok: true } | { ok: false; failure: RunFailure }

export type FailureRoute = "retry" | "review" | "refused"

export function isPromise<T>(value: T | Promise<T>): value is Promise<T> {
  return value instanceof Promise
}

/** The settled form of a result: no result is a success. */
export function settled(result: RunResult): Settled {
  return !result || result.ok ? { ok: true } : { ok: false, failure: result.failure }
}

/** Settles a pending run; a rejection becomes a `rejected` failure, so a host never stays busy. */
export function settlePending(outcome: Promise<RunResult>): Promise<Settled> {
  return outcome.then(settled, (rejection: unknown) => ({
    ok: false,
    failure: { source: "rejected", detail: rejection instanceof Error ? rejection.message : String(rejection) },
  }))
}

/** How a host shows the failure: the library's own hint; a transport failure or a rejection may succeed on retry. */
export function failureRoute(failure: RunFailure): FailureRoute {
  if (failure.source !== "library") return "retry"
  return failure.error.retry === "none" ? "refused" : failure.error.retry
}

const LIBRARY_FAILURE: Record<LibraryErrorCode, (m: Messages) => string> = {
  invalid_input: (m) => m.action_failure_invalid_input(),
  not_found: (m) => m.action_failure_not_found(),
  conflict: (m) => m.action_failure_conflict(),
  identity_conflict: (m) => m.action_failure_identity_conflict(),
  access_denied: (m) => m.action_failure_access_denied(),
  source_unavailable: (m) => m.action_failure_source_unavailable(),
  unsupported_format: (m) => m.action_failure_unsupported_format(),
  metadata_unreadable: (m) => m.action_failure_metadata_unreadable(),
  provider_unavailable: (m) => m.action_failure_provider_unavailable(),
  persistence_failure: (m) => m.action_failure_persistence_failure(),
  no_byte_proof: (m) => m.action_failure_no_byte_proof(),
  symlinks_unavailable: (m) => m.action_failure_symlinks_unavailable(),
  links_unsupported: (m) => m.action_failure_links_unsupported(),
  canceled: (m) => m.status_canceled(),
  correction_unpatchable: (m) => m.action_failure_correction_unpatchable(),
  correction_format_unpatchable: (m) => m.action_failure_correction_format_unpatchable(),
  session_not_ready: (m) => m.action_failure_session_not_ready(),
  own_copy: (m) => m.action_failure_own_copy(),
}

/** A recorded reason in the reader's language when it is a library error code (an Activity refusal's `reasons`); null for any other text. */
export function libraryCodeMessage(m: Messages, reason: string): string | null {
  return Object.hasOwn(LIBRARY_FAILURE, reason) ? LIBRARY_FAILURE[reason as LibraryErrorCode](m) : null
}

const recorded = new WeakSet<object>()

/** Logs a library failure's code once per failure object, however often a view words it. A transport failure's detail is not logged here. */
export function recordFailure(failure: RunFailure): void {
  if (failure.source !== "library" || recorded.has(failure)) return
  recorded.add(failure)
  console.error(`PlateVault: error code: ${String(failure.error.code)}`)
}

/** The failure in the reader's language. An IPC failure's or a rejection's `detail` is a log diagnostic, never shown. A code outside the table is worded generically; the failure is logged once, never thrown on. */
export function failureMessage(m: Messages, failure: RunFailure): string {
  if (failure.source !== "library") return m.action_failure_unreachable()
  recordFailure(failure)
  if (failure.error.masterRefusal?.reason === "camera_conflict") return m.action_failure_camera_conflict()
  if (failure.error.identityReason === "no_stable_folder_id") return m.action_failure_no_stable_folder_id()
  const code = String(failure.error.code)
  const resolve = Object.hasOwn(LIBRARY_FAILURE, code) ? LIBRARY_FAILURE[code as LibraryErrorCode] : undefined
  return resolve ? resolve(m) : m.action_failure_unknown()
}

/** A failed call the library refused with an `ErrorResponse`. */
export type Refused = { ok: false; failure: Extract<LibraryFailure, { source: "library" }> }

/** Whether the library refused `result` with one of `codes`; the library's own answer, never a transport failure. */
export function isRefusal<T>(result: ActionResult<T>, ...codes: LibraryErrorCode[]): result is Refused {
  return !result.ok && result.failure.source === "library" && (codes as string[]).includes(String(result.failure.error.code))
}

/** The library's stale-revision answer: the record changed since it was read. */
export function isConflict<T>(result: ActionResult<T>): result is Refused {
  return isRefusal(result, "conflict")
}

/** A `conflict` answer made on this side, for a write whose outcome is unknown (a lost reply) or whose record is gone. `fields` overrides the defaults (a retry hint of `retry`, nothing else set). */
export function conflictError(fields: Partial<ErrorResponse> = {}): ErrorResponse {
  return {
    code: "conflict",
    identity: null,
    scope: null,
    retry: "retry",
    currentRevision: null,
    successors: [],
    window: null,
    correction: null,
    field: null,
    drift: null,
    identityReason: null,
    masterRefusal: null,
    refused: [],
    ...fields,
  }
}

/**
 * A failed read's message, from the error a query holds: the library's code from the catalogue, else `fallback`.
 * A read saves nothing, so `persistence_failure` says the library could not be read.
 */
export function readFailureText(m: Messages, error: unknown, fallback: string = m.home_read_failed()): string {
  const failure = failureOf(error)
  return failure ? readFailureMessage(m, failure) : fallback
}

/**
 * The failure of a read: like `failureMessage`, except that `persistence_failure` says the library could
 * not be read. A read saves nothing, so "couldn't save" would send the reader to retry an action that never ran.
 */
export function readFailureMessage(m: Messages, failure: RunFailure): string {
  if (failure.source === "library" && failure.error.code === "persistence_failure") return m.action_failure_read_persistence_failure()
  return failureMessage(m, failure)
}
