/**
 * The library IPC boundary and the action-result contract.
 *
 * Every call from this frontend to the rebuilt library runtime goes through
 * this module. It wraps the generated client,
 * `apps/desktop/src/bindings/library-index.ts`, which
 * `library_specta_builder()` exports from the command list that the
 * `platevault-library` host registers (`library_shell.rs`). No other module
 * imports the generated file: its DTO types and event names are re-exported
 * from here. Nothing here dispatches to a mock or validates through the
 * legacy `ContractError` shape.
 *
 * Contract for components and features:
 *
 * - `library.<command>(...args)` calls one registered command and resolves an
 *   `ActionResult`. It never rejects. An `Action.run` returns that result
 *   unchanged, so its runner reports success only for `{ ok: true }`.
 * - `{ ok: false, failure }` carries a `LibraryFailure`:
 *   - `source: "library"`: the library answered with its structured
 *     `ErrorResponse` and wrote nothing. No English crosses IPC: word the
 *     failure from the message catalogue by `error.code`. `retry` names the
 *     next step (`retry`, `review` or `none`); `identity`, `scope`,
 *     `currentRevision`, `successors`, `window` and `correction` name what
 *     the failure concerns.
 *   - `source: "ipc"`: no structured answer came back. The call failed in
 *     transport or in argument decoding, or the command is unknown to the
 *     host. `detail` is an English diagnostic for logs, never for display.
 * - A failure keeps the draft. Never show a result before `{ ok: true }`, and
 *   invalidate the affected queries only after it.
 * - `data(pending)` turns an `ActionResult` into its data or a thrown
 *   `LibraryError`, for a TanStack `queryFn` or `mutationFn`. `failureOf`
 *   reads the `LibraryFailure` back from a query or mutation error.
 * - Pass the revision, identity, digest and reviewed basis a command's
 *   request carries exactly as the previous read returned them; the library
 *   refuses a stale one with `conflict`.
 */
import { recordFailure } from "@/components/app/run-result"
import { isTauri } from "@tauri-apps/api/core"
import * as generated from "../../../desktop/src/bindings/library-index"
import type {
  ErrorResponse as GeneratedErrorResponse,
  RetryAction,
  TrashRefusal,
} from "../../../desktop/src/bindings/library-index"

export type * from "../../../desktop/src/bindings/library-index"

/**
 * The library's structured refusal, as Rust's `ErrorResponse` sends it:
 * `refused` names every approved Trash item a conflict turned back.
 */
// shortcut: the committed bindings predate `refused`; drop this once
// library-index.ts is regenerated with it.
export type ErrorResponse = GeneratedErrorResponse & { refused: TrashRefusal[] }
export {
  ACTIVITY_CHANGED_EVENT,
  APPLY_WAITING_EVENT,
  ASSUMED_BORTLE_CLASS,
  BANDS,
  BOOT_READY_EVENT,
  BORTLE_CLASSES,
  BUILTIN_PRESETS,
  CLEAN_UP_PROGRESS_EVENT,
  DARKNESS_LEVELS,
  DARKNESS_SUN_ANGLES,
  DEFAULT_SPLIT_CENTRE_OFFSET_ARCMIN,
  DEFAULT_SPLIT_ROTATION_DEG,
  IMPORT_DEVICES_EVENT,
  IMPORT_HASHING_EVENT,
  MAX_LEAD_MINUTES,
  MAX_SAMPLE_SIDE,
  MAX_TILE_LEVEL,
  MAX_TILE_SIDE,
  MEASUREMENT_PROGRESS_EVENT,
  MIN_LEAD_MINUTES,
  MOON_AVOIDANCE_RANGES,
  MOON_PENALTY_THRESHOLDS,
  NAMED_PASSBANDS,
  NATIVE_QUIT_CONFIRM_EVENT,
  NEW_CAPTURES_EVENT,
  PASSBAND_LIMITS,
  PLAN_CRITERIA_LIMITS,
  PLAN_CRITERIA_SEED,
  PLANNER_CATALOGUES,
  PROJECT_LIFECYCLES,
  REMINDER_OPEN_EVENT,
  SCAN_PROGRESS_EVENT,
  SQM_OVERRIDE_RANGE,
  STANDARD_FILTERS,
  STANDARD_LINES,
  STANDARD_WIDTHS_NM,
  SYNODIC_DAYS,
  UPDATE_OFFER_EVENT,
  UPDATE_STATUS_EVENT,
} from "../../../desktop/src/bindings/library-index"

type Commands = typeof generated.commands

/** A command the library host registers, by its generated client name. */
export type LibraryCommand = keyof Commands

/** The arguments of `command`. */
export type LibraryArgs<C extends LibraryCommand> = Parameters<Commands[C]>

type Settled<C extends LibraryCommand> = Awaited<ReturnType<Commands[C]>>

type OkData<R> = R extends { status: "ok"; data: infer T } ? T : never

/** What `command` returns when it succeeds: the envelope's `data`, or the bare value of a command that cannot fail. */
export type LibraryData<C extends LibraryCommand> = [Settled<C>] extends [{ status: "ok" | "error" }]
  ? OkData<Settled<C>>
  : Settled<C>

/** Why a library call did not succeed. */
export type LibraryFailure =
  | { source: "library"; command: LibraryCommand; error: ErrorResponse }
  | { source: "ipc"; command: LibraryCommand; detail: string }

/** The outcome of one library call, as an action's `run` returns it. */
export type ActionResult<T> = { ok: true; data: T } | { ok: false; failure: LibraryFailure }

/** A `LibraryFailure` thrown for TanStack Query, which expects a failed read or write to reject. */
export class LibraryError extends Error {
  readonly failure: LibraryFailure

  constructor(failure: LibraryFailure) {
    super(`${failure.command}: ${failure.source === "library" ? failure.error.code : failure.detail}`)
    this.name = "LibraryError"
    this.failure = failure
    recordFailure(failure)
  }
}

type LibraryClient = {
  readonly [C in LibraryCommand]: (...args: LibraryArgs<C>) => Promise<ActionResult<LibraryData<C>>>
}

/** Listeners told of each successful library call that may have changed the catalog. */
const writeListeners = new Set<(command: LibraryCommand) => void>()

/**
 * Call `listener` after every successful `library.*` call. Reads through
 * `libraryReads` (what `libraryQuery` uses) do not count, so a refresh that
 * re-reads cannot announce itself again.
 */
export function onLibraryWrite(listener: (command: LibraryCommand) => void): () => void {
  writeListeners.add(listener)
  return () => void writeListeners.delete(listener)
}

/**
 * Commands that only read, preview, pick or talk to the shell, so they never change the catalog.
 * A call to one is not announced: a read made by a refresh must not trigger the
 * next refresh, and a picker or preview is no reason to refetch every page.
 * Anything not listed counts as a write (the safe default).
 */
const READS: ReadonlySet<LibraryCommand> = new Set<LibraryCommand>([
  "projectGroupNameKeys", "libraryListLocations", "libraryScanStatus", "libraryListSessions", "libraryTrashedAssets", "librarySession",
  "librarySessionDuplicates", "libraryPreviewMetadata", "librarySearchTargets", "libraryResolveTarget",
  "libraryListEquipment", "libraryListUnlinkedRigs", "libraryTargetCoverage", "libraryReviewRemap", "libraryReviewRetireLocation",
  "libraryListOperations", "libraryLocationFootprints", "libraryRetiredResultsNotices", "libraryUnreadScopes", "libraryDataLocation",
  "libraryBuildIdentity", "libraryDeveloperMode", "librarySessionFilterCounts", "librarySessionsBrowse",
  "libraryCheckSymlinks", "libraryCleanupReview", "calibrationListInputs", "calibrationInput",
  "calibrationReviewAdoption", "calibrationImportMastersPreview", "calibrationImportMastersPick",
  "calibrationReviewOwnCopyTrash", "calibrationTrashMasterReview", "calibrationListAdoptions",
  "calibrationCustodyFacts", "calibrationNeeds", "calibrationBetterMatches", "calibrationCandidates",
  "calibrationMasterVersions", "calibrationMasterUse", "calibrationProcesses", "calibrationRawsRetirement",
  "importSourcesList", "importStatus", "importList", "importSplitPreview", "importDevicesList",
  "libraryListRigFilters", "libraryListCameras", "libraryListRigVersions", "libraryListTelescopes",
  "libraryListReducers", "libraryListFilters", "libraryNormalizeFilterValues", "libraryIssues",
  "libraryPreferences", "librarySetupState", "libraryBrowseRoots", "libraryBrowseFolder", "libraryPickFolder",
  "libraryPickFile", "libraryPickFileIn", "libraryReveal", "libraryUpdateStatus", "libraryUpdateOffer",
  "libraryUpdateCheck", "libraryUpdateCheckOnStartup", "libraryNativeMenuSetLabels", "libraryNativeQuitAnswer",
  "libraryReminderOpenTake", "libraryOpenDeveloperSettings", "projectInputs", "projectApplyStatus",
  "projectApplyLatest", "projectFolderDefault", "projectFolderCheck", "projectFolderLinkRecommendation",
])

function libraryClient(announce: boolean): LibraryClient {
  return Object.freeze(
    Object.fromEntries(
      Object.entries(generated.commands).map(([command, call]) => [
        command,
        async (...args: unknown[]) => {
          const result = await settle(command as LibraryCommand, () =>
            (call as (...callArgs: unknown[]) => Promise<unknown>)(...args),
          )
          if (announce && result.ok && !READS.has(command as LibraryCommand)) for (const listener of [...writeListeners]) listener(command as LibraryCommand)
          return result
        },
      ]),
    ),
  ) as LibraryClient
}

/** Every registered command, resolving an `ActionResult` instead of rejecting. */
export const library: LibraryClient = libraryClient(true)

/** The same commands for reads that must not count as a change (`libraryQuery`'s `queryFn`). */
export const libraryReads: LibraryClient = libraryClient(false)

/** The data of a successful call; a failed one throws its `LibraryError`. */
export async function data<T>(pending: Promise<ActionResult<T>>): Promise<T> {
  const result = await pending
  if (result.ok) return result.data
  throw new LibraryError(result.failure)
}

/** True inside the desktop shell, where the library host answers; false in a browser preview or a test that sets up no shell. */
export function inShell(): boolean {
  return isTauri()
}

/** The `LibraryFailure` a query or mutation failed with; null for any other error. */
export function failureOf(error: unknown): LibraryFailure | null {
  return error instanceof LibraryError ? error.failure : null
}

/**
 * Settle one generated call. A fallible command's generated wrapper resolves
 * `{ status, data | error }` for any rejection that is not a JS `Error`, so a
 * Tauri string rejection, such as an unknown command, arrives as `error` too:
 * only a structured `ErrorResponse` counts as the library's answer. A
 * command that cannot fail resolves its data bare and rejects only in
 * transport.
 */
async function settle<T>(command: LibraryCommand, call: () => Promise<unknown>): Promise<ActionResult<T>> {
  let answer: unknown
  try {
    answer = await call()
  } catch (rejection) {
    return { ok: false, failure: failure(command, rejection) }
  }
  if (!isEnvelope(answer)) return { ok: true, data: answer as T }
  if (answer.status === "ok") return { ok: true, data: answer.data as T }
  return { ok: false, failure: failure(command, answer.error) }
}

type Envelope = { status: "ok"; data: unknown } | { status: "error"; error: unknown }

/** The generated wrapper's result object: exactly `status` plus `data` or `error`. */
function isEnvelope(value: unknown): value is Envelope {
  if (typeof value !== "object" || value === null) return false
  const keys = Object.keys(value)
  if (keys.length !== 2 || !keys.includes("status")) return false
  const { status } = value as { status: unknown }
  return (status === "ok" && keys.includes("data")) || (status === "error" && keys.includes("error"))
}

function failure(command: LibraryCommand, rejection: unknown): LibraryFailure {
  if (!isErrorResponse(rejection)) return { source: "ipc", command, detail: describe(rejection) }
  // A numeric wire code is normalised to text here, so the catalogue lookup sees one type.
  const result: LibraryFailure = { source: "library", command, error: { ...rejection, code: String(rejection.code) } as ErrorResponse }
  // Logged where the failure is received: once per failure, whether or not a view words it.
  recordFailure(result)
  return result
}

const RETRY_ACTIONS: Record<RetryAction, true> = { retry: true, review: true, none: true }

/** The library's structured answer: a string code, a known next step and its successor list. */
function isErrorResponse(value: unknown): value is ErrorResponse {
  if (typeof value !== "object" || value === null) return false
  const { code, retry, successors } = value as Record<string, unknown>
  return (
    (typeof code === "string" || typeof code === "number") &&
    typeof retry === "string" &&
    Object.hasOwn(RETRY_ACTIONS, retry) &&
    Array.isArray(successors)
  )
}

function describe(rejection: unknown): string {
  if (rejection instanceof Error) return rejection.message
  if (typeof rejection === "string") return rejection
  try {
    return JSON.stringify(rejection) ?? String(rejection)
  } catch {
    return String(rejection)
  }
}
