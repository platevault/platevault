/**
 * Wrap up (065 PRJ-FR-14/15/25/32, 071 STO-FR-01 to 08, 13 to 17; D-W174,
 * owner 2026-12-10): one Wrap up ▾ menu in the Project header with Close,
 * Clean up, Move to Trash and Archive; there is no Wrap up stage. Each item
 * opens its own dialog holding only the settings that action needs and one
 * confirm button. Each dialog opens on the
 * library's review of its action and its confirm echoes that review (its
 * revision, generation or digest), so a review that moved is refused with
 * `conflict` and re-read, never carried out blind.
 *
 * - Close (`wrap-up-close.tsx`): closes the Project with no archive; every
 *   file stays where it is.
 * - Clean up: which intermediates go: the entries still in the installed
 *   View (Copies ticked, Symlinks unticked) and the files `View (previous)/`
 *   holds (unticked). A link is deleted, a copy or leftover goes to the OS
 *   Trash once it re-verifies; anything else stays, named with why.
 * - Move to Trash: which groups go (rejected frames, Processing files,
 *   duplicate copies), each moved whole or not at all.
 * - Archive: the destination (the library's Default preselected) and what
 *   happens to the originals (the library retires them to the OS Trash once
 *   each copy verifies). Confirming closes the Project for good.
 *
 * The library runs them in order (Clean up, Trash, Archive), and closes only on
 * Archive's turn: an item whose turn has not come, or that is recorded, is
 * unavailable and says so.
 * Confirming with nothing ticked records the action Skipped. A pending
 * change or a running operation holds every item (WrapUpBlocker). A
 * Closing, Closed or Archived Project has no Wrap up menu; a running
 * archive shows above the tabs with Stop, and the next start resumes it.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Square } from "lucide-react"
import { type ReactNode, useEffect, useState } from "react"
import {
  type ArchiveDestinationCheck,
  type ArchiveProgress,
  type ArchiveFile,
  type ArchiveSessionOffer,
  type CleanUpEntry,
  type ItemReason,
  type CleanUpReport,
  failureOf,
  type KeptViewLink,
  library,
  type TrashGroup,
  type TrashGroupOffer,
  type TrashReport,
  type WrapUpStatus,
  type WrapUpStep,
} from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import { DigestText, KeyValueList, PathText } from "@/components/app/data"
import { ActionError, Notice, TableSkeleton, toast } from "@/components/app/feedback"
import { FileReview } from "@/components/app/confirm-dialog"
import type { Action, Blocker, Column, FileRow, StepLink } from "@/components/app/contracts"
import { SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import type { ObjectMenu } from "@/components/templates/parts"
import { startClose, stopClose, useCloseRun } from "./close-run"
import { closeUnavailable, WrapUpCloseDialog } from "./wrap-up-close"
import { formatBytes, formatCount, formatDateTime } from "@/lib/format"
import { operationText } from "./apply-words"
import type { Messages } from "@/lib/i18n"
import { closeStatusQuery, invalidateProjectReads, isLocked, type ProjectHeader, projectWrite, wrapUpStatusQuery } from "./queries"
import { pathText, reasonText } from "./words"

export const WRAP_UP_STEPS: readonly WrapUpStep[] = ["clean_up", "trash", "archive"]

function stepLabel(m: Messages, step: WrapUpStep): string {
  return step === "clean_up" ? m.wrapup_clean_up() : step === "trash" ? m.common_move_to_trash() : m.wrapup_archive_title()
}

/** Why no menu item can run now, with where it is resolved; null while Wrap up opens. */
function wrapUpGate(m: Messages, status: WrapUpStatus, viewLink: StepLink): { reason: string; blockers: Blocker[] } | null {
  const blocker = status.blocker
  if (!blocker || blocker.blocker === "not_open") return null
  if (blocker.blocker === "pending_changes") return { reason: m.flow_wrapup_pending({ count: blocker.count }), blockers: [{ label: m.flow_wrapup_apply_or_discard(), link: viewLink }] }
  return { reason: m.apply_blocker_operation_running({ operation: operationText(m, blocker.kind) }), blockers: [] }
}

/** Why `step` can't open now: held by a gate, recorded, or its turn not come; undefined when it can. */
export function wrapUpItemUnavailable(m: Messages, status: WrapUpStatus, step: WrapUpStep, gate: ReturnType<typeof wrapUpGate>): Action["unavailable"] {
  const action = m.actions_blocked({ action: stepLabel(m, step) })
  const record = status.records.find((r) => r.step === step)
  if (record) return { action, reason: record.outcome === "skipped" ? m.stepflow_skip() : m.stepflow_finished_on({ date: formatDateTime(record.recordedAt) }), blockers: [] }
  if (gate) return { action, ...gate }
  if (step !== status.current) {
    const before = status.current ?? WRAP_UP_STEPS[WRAP_UP_STEPS.indexOf(step) - 1]!
    return { action, reason: m.wrapup_after({ step: stepLabel(m, before) }), blockers: [] }
  }
  return undefined
}

/** Wrap up in the Project header: its menu (none once the Project is locked), what its actions leave on the page, and its dialogs. */
export interface WrapUpChrome {
  menu: ObjectMenu | null
  lead: ReactNode
  dialogs: ReactNode
}

/** Close first, then the library's own order. */
type WrapUpItem = "close" | WrapUpStep
const WRAP_UP_ITEMS: readonly WrapUpItem[] = ["close", ...WRAP_UP_STEPS]

export function useWrapUp(header: ProjectHeader): WrapUpChrome {
  const m = useMessages()
  const read = useQuery(wrapUpStatusQuery(header.id))
  // Until the status arrives every item is shown, held with why.
  const status: WrapUpStatus = read.data ?? { projectId: header.id, lifecycle: header.lifecycle, desiredRevision: header.revision, blocker: null, records: [], current: null }
  const locked = isLocked(status.lifecycle)
  const viewLink: StepLink = { to: "/projects/$projectId", params: { projectId: header.id }, search: { stage: "view" } }
  const [open, setOpen] = useState<WrapUpItem | null>(null)
  const gate = wrapUpGate(m, status, viewLink)
  const views: Record<WrapUpStep, WrapUpActionView> = {
    clean_up: useCleanUpAction(header, !locked && open === "clean_up"),
    trash: useTrashAction(header, !locked && open === "trash"),
    archive: useArchiveAction(header, status, !locked && open === "archive"),
  }
  const label = (item: WrapUpItem) => (item === "close" ? m.wrapup_close_title() : stepLabel(m, item))
  const readFailure = read.error ? failureOf(read.error) : null
  const readError = read.error ? (readFailure ? failureMessage(m, readFailure) : m.action_failure_unreachable()) : null
  const unavailable = (item: WrapUpItem): Action["unavailable"] => {
    if (!read.data) return { action: m.actions_blocked({ action: label(item) }), reason: readError ?? m.common_loading(), blockers: [] }
    // The library closes only on Archive's turn, so Close is held as Archive is.
    return item === "close" ? closeUnavailable(m, wrapUpItemUnavailable(m, status, "archive", gate)) : wrapUpItemUnavailable(m, status, item, gate)
  }
  const items: Action[] = WRAP_UP_ITEMS.map((item) => ({ id: `wrap-up-${item}`, label: label(item), opensDialog: true, unavailable: unavailable(item), run: () => setOpen(item) }))
  const closing = views.archive.closing
  const lead =
    readError && !read.data ? (
      // Every item stays held until the status reads; Retry reads it again.
      <ActionError message={readError} onRetry={() => void read.refetch()} />
    ) : closing !== null && closing !== undefined ? (
      views.archive.closingView
    ) : status.lifecycle === "closing" ? (
      <ClosingNotice projectId={header.id} />
    ) : (
      <>
        {views.clean_up.result}
        {views.trash.result}
      </>
    )
  const dialogs = locked ? null : (
    <>
      <WrapUpCloseDialog header={header} status={status} open={open === "close"} onOpenChange={(next) => setOpen(next ? "close" : null)} />
      {WRAP_UP_STEPS.map((step) => (
        <FormDialog key={step} open={open === step} onOpenChange={(next) => setOpen(next ? step : null)} title={stepLabel(m, step)} size="lg" confirm={views[step].confirm}>
          {open === step ? views[step].fields : null}
        </FormDialog>
      ))}
    </>
  )
  return { menu: locked ? null : { label: m.wrapup_action(), items }, lead, dialogs }
}

/** One action's dialog: its confirm and its settings. */
interface WrapUpActionView {
  confirm: Action
  fields: ReactNode
  /** What a confirmed action left in place, each file with why; stays on the page once the dialog closes (STO-FR-05). */
  result?: ReactNode
  /** Archive only: a Close running now, or its settled archive, and how it reads. */
  closing?: ArchiveProgress | "running" | null
  closingView?: ReactNode
}

/** A Project left Closing: its archive finishes, or resumes at the next start; Stop halts it. */
function ClosingNotice({ projectId }: { projectId: string }) {
  const m = useMessages()
  const stop: Action = { id: "stop-archive", label: m.wrapup_stop_archive(), icon: Square, run: () => stopClose(projectId) }
  return (
    <Notice tone="info" title={m.wrapup_closing_state()}>
      <ActionButton action={stop} />
    </Notice>
  )
}

/** The read a step opens on: loading, its failure with Retry, or the step. */
function Reviewed<T>({ read, children }: { read: { data: T | undefined; error: unknown; fetchStatus: string; refetch: () => unknown }; children: (data: T) => ReactNode }) {
  const m = useMessages()
  if (read.error) {
    const failure = failureOf(read.error)
    return <ActionError message={failure ? failureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void read.refetch()} />
  }
  // A read that is not enabled (a step neither viewed nor current) shows nothing rather than loading for ever.
  if (read.data === undefined && read.fetchStatus === "idle") return null
  if (read.data === undefined) return <TableSkeleton rows={4} columns={3} label={m.common_loading()} />
  return <>{children(read.data)}</>
}

/** Proceed while the step's review is still on its way: shown, never run. */
function loadingAction(m: Messages, id: string, label: string): Action {
  return { id, label, unavailable: { action: m.actions_blocked({ action: label }), reason: m.common_loading(), blockers: [] }, run: () => undefined }
}

/** The files a step left in place, each with why. */
function KeptNotice({ kept }: { kept: { path: string; reason: string }[] }) {
  const m = useMessages()
  if (kept.length === 0) return null
  const columns: Column<(typeof kept)[number]>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => r.path, sortValue: (r) => r.path, rowHeader: true, truncate: true },
    { id: "reason", header: m.dialog_col_status(), cell: (r) => r.reason, sortValue: (r) => r.reason, truncate: true },
  ]
  return (
    <Notice tone="warning" title={m.wrapup_kept_in_place({ count: kept.length })}>
      <BoxTable label={m.wrapup_kept_in_place({ count: kept.length })} rows={kept} columns={columns} getRowId={(r) => r.path} />
    </Notice>
  )
}

// ---------------------------------------------------------------------------
// Clean up
// ---------------------------------------------------------------------------

function entryKind(m: Messages, entry: CleanUpEntry): string {
  if (entry.kind.kind === "leftover") return m.wrapup_cleanup_previous()
  return entry.kind.placement.kind === "symlink" ? m.wrapup_cleanup_link() : m.wrapup_cleanup_copy()
}

const entryId = (e: CleanUpEntry) => pathText(e.path)

/** The other open Projects that still reference the entry's original, by count and name (STO-FR-02); null when none do. */
function usedByText(m: Messages, entry: CleanUpEntry): string | null {
  if (entry.otherProjects.length === 0) return null
  return m.wrapup_cleanup_used_by({ count: entry.otherProjects.length, names: entry.otherProjects.map((p) => p.name).join(", ") })
}

/** The original's full path, as the catalogue records it (already at its root), for sorting. */
function originalSort(entry: CleanUpEntry): string {
  const original = entry.retainedOriginal
  return original.evidence === "missing" ? "" : pathText(original.path)
}

/**
 * The retained original on record: its full path once and its whole SHA-256, wrapped and selectable so it can be
 * copied. A leftover an earlier Apply placed names the original it came from without claiming it still matches;
 * with none on record, it says so plainly.
 */
function OriginalCell({ m, entry }: { m: Messages; entry: CleanUpEntry }) {
  const original = entry.retainedOriginal
  if (original.evidence === "missing") return <>{m.wrapup_cleanup_original_missing()}</>
  return (
    <>
      {original.evidence === "placed_from" ? m.wrapup_cleanup_original_placed_from() : null}
      <PathText path={pathText(original.path)} />
      <DigestText text={m.wrapup_cleanup_sha256({ digest: original.sha256 })} />
    </>
  )
}

/** What a screen reader hears with the row's checkbox: its path and why it needs a look, when it does. */
function entryLabel(m: Messages, entry: CleanUpEntry): string {
  const detail = usedByText(m, entry) ?? (entry.retainedOriginal.evidence === "missing" ? m.wrapup_cleanup_original_missing() : null)
  return detail ? m.wrapup_cleanup_row_label({ path: entryId(entry), detail }) : entryId(entry)
}

function cleanUpSummary(m: Messages, report: CleanUpReport): string {
  const count = (outcome: "deleted" | "trashed" | "kept") => report.results.filter((r) => r.outcome.outcome === outcome).length
  return m.wrapup_cleanup_done({ deleted: count("deleted"), trashed: count("trashed"), kept: count("kept") })
}

function useCleanUpAction(header: ProjectHeader, enabled: boolean): WrapUpActionView {
  const m = useMessages()
  const client = useQueryClient()
  const read = useQuery({ ...libraryQuery("projectCleanUpReview", header.id), enabled })
  const review = read.data
  // Null keeps the review's own preselection (Copies ticked, Symlinks and leftovers not) until the user ticks.
  const [ticked, setTicked] = useState<string[] | null>(null)
  const [report, setReport] = useState<CleanUpReport | null>(null)
  // Each opening starts from the review's preselection.
  useEffect(() => {
    if (enabled) setTicked(null)
  }, [enabled])
  const selected = ticked ?? review?.entries.filter((e) => e.preselected).map(entryId) ?? []
  const chosen = review?.entries.filter((e) => selected.includes(entryId(e))) ?? []
  const label = chosen.length > 0 ? m.wrapup_clean_up() : m.stepflow_skip()
  const confirm: Action = !review
    ? loadingAction(m, "clean-up", label)
    : {
        id: "clean-up",
        label,
        kind: chosen.length > 0 ? "destructive" : undefined,
        run: async () => {
          const result = await projectWrite(client, () => library.projectCleanUp({ projectId: header.id, desiredRevision: review.desiredRevision, generation: review.generation, selected: chosen.map((e) => e.path) }))
          if (result.ok) {
            setReport(result.data)
            toast({ message: cleanUpSummary(m, result.data) })
          }
          return result
        },
      }
  const columns: Column<CleanUpEntry>[] = [
    { id: "file", header: m.dialog_col_file(), cell: entryId, sortValue: entryId, rowHeader: true, truncate: true },
    { id: "kind", header: m.project_col_kind(), cell: (e) => entryKind(m, e), sortValue: (e) => entryKind(m, e) },
    {
      id: "references",
      header: m.wrapup_cleanup_col_references(),
      cell: (e) => usedByText(m, e) ?? m.wrapup_cleanup_no_references(),
      sortValue: (e) => e.otherProjects.length,
    },
    { id: "original", header: m.wrapup_cleanup_col_original(), cell: (e) => <OriginalCell m={m} entry={e} />, sortValue: originalSort },
    { id: "size", header: m.dialog_col_size(), cell: (e) => formatBytes(e.sizeBytes), sortValue: (e) => e.sizeBytes, align: "right" },
  ]
  const referenced = review?.entries.filter((e) => e.otherProjects.length > 0).length ?? 0
  const kept = report?.results.flatMap((r) => (r.outcome.outcome === "kept" ? [{ path: pathText(r.path), reason: reasonText(m, r.outcome.reason.code) }] : [])) ?? []
  const fields = (
    <>
      {referenced > 0 ? <Notice tone="info" title={m.wrapup_cleanup_referenced_notice({ count: referenced })} /> : null}
      <Reviewed read={read}>
        {(data) => (
          <>
            <BoxTable
              label={m.wrapup_cleanup_view_title()}
              rows={data.entries}
              columns={columns}
              getRowId={entryId}
              selection={{ selected, onChange: setTicked, rowLabel: (e) => entryLabel(m, e) }}
              empty={m.wrapup_offer_view_none()}
            />
            <p>{m.wrapup_entries_to_clean({ count: formatCount(chosen.length) })}</p>
          </>
        )}
      </Reviewed>
    </>
  )
  return { confirm, fields, result: <KeptNotice kept={kept} /> }
}

// ---------------------------------------------------------------------------
// Trash
// ---------------------------------------------------------------------------

function groupLabel(m: Messages, group: TrashGroup): string {
  return group === "rejected_frames" ? m.wrapup_offer_rejects() : group === "processing_files" ? m.wrapup_offer_processing_label() : m.wrapup_offer_duplicates_label()
}

function trashRows(m: Messages, group: TrashGroupOffer): FileRow[] {
  return group.items.flatMap((item) =>
    item.files.map((f): FileRow => ({
      file: pathText(f),
      from: pathText(f),
      action: "trash",
      size: item.files.length > 0 ? Math.round(item.sizeBytes / item.files.length) : 0,
      // A duplicate names the copy it keeps (J27 S13).
      status: item.kept ? { label: m.wrapup_keeps_copy({ name: pathText(item.kept) }) } : undefined,
    })),
  )
}

function useTrashAction(header: ProjectHeader, enabled: boolean): WrapUpActionView {
  const m = useMessages()
  const client = useQueryClient()
  const read = useQuery({ ...libraryQuery("projectTrashReview", header.id), enabled })
  const review = read.data
  const offered = review?.groups.filter((g) => g.items.length > 0) ?? []
  const [ticked, setTicked] = useState<string[] | null>(null)
  const [report, setReport] = useState<TrashReport | null>(null)
  useEffect(() => {
    if (enabled) setTicked(null)
  }, [enabled])
  const selected = ticked ?? offered.filter((g) => g.preselected).map((g) => g.group)
  const chosen = offered.filter((g) => selected.includes(g.group))
  const label = chosen.length > 0 ? m.common_move_to_trash() : m.stepflow_skip()
  const confirm: Action = !review
    ? loadingAction(m, "trash", label)
    : {
        id: "trash",
        label,
        kind: chosen.length > 0 ? "destructive" : undefined,
        run: async () => {
          const result = await projectWrite(client, () => library.projectWrapUpTrash({ projectId: header.id, digest: review.digest, ticked: chosen.map((g) => g.group) }))
          if (result.ok) {
            setReport(result.data)
            toast({ message: m.wrapup_trash_done({ moved: result.data.moved.length, refused: result.data.refused.length }) })
          }
          return result
        },
      }
  const columns: Column<TrashGroupOffer>[] = [
    { id: "group", header: m.project_col_kind(), cell: (g) => groupLabel(m, g.group), sortValue: (g) => groupLabel(m, g.group), rowHeader: true },
    { id: "items", header: m.wrapup_col_detail(), cell: (g) => m.wrapup_items({ count: g.items.length }), sortValue: (g) => g.items.length, align: "right" },
    { id: "size", header: m.dialog_col_size(), cell: (g) => formatBytes(g.sizeBytes), sortValue: (g) => g.sizeBytes, align: "right" },
    { id: "refused", header: m.wrapup_refused(), cell: (g) => (g.refused.length > 0 ? m.wrapup_items({ count: g.refused.length }) : "–"), sortValue: (g) => g.refused.length, align: "right" },
  ]
  // What stays: each row's refusals as the review names them; what the Trash move itself left stays on the page.
  const refused = (review?.groups.flatMap((g) => g.refused) ?? []).map((r) => ({ path: pathText(r.path), reason: reasonText(m, r.reason.code) }))
  const left = (report?.refused ?? []).map((r) => ({ path: pathText(r.path), reason: reasonText(m, r.reason.code) }))
  const fields = (
    <>
      <Reviewed read={read}>
        {(data) => (
          <>
            <BoxTable
              label={m.common_move_to_trash()}
              rows={data.groups.filter((g) => g.items.length > 0)}
              columns={columns}
              getRowId={(g) => g.group}
              selection={{ selected, onChange: setTicked, rowLabel: (g) => groupLabel(m, g.group) }}
              empty={m.wrapup_nothing_to_trash()}
            />
            {data.protectedMasters.length > 0 ? <Notice tone="info" title={m.wrapup_protected_masters({ count: data.protectedMasters.length })} /> : null}
            <p>{m.wrapup_files_to_trash({ count: formatCount(chosen.reduce((n, g) => n + trashRows(m, g).length, 0)) })}</p>
            {chosen.length > 0 ? <FileReview groups={chosen.map((g) => ({ label: groupLabel(m, g.group), rows: trashRows(m, g), defaultOpen: true }))} /> : null}
          </>
        )}
      </Reviewed>
      <KeptNotice kept={refused} />
    </>
  )
  return { confirm, fields, result: <KeptNotice kept={left} /> }
}

// ---------------------------------------------------------------------------
// Archive (Close project…)
// ---------------------------------------------------------------------------

function offerStatus(m: Messages, offer: ArchiveSessionOffer): string {
  if (offer.keptBy.length > 0) return m.wrapup_stays_used_by({ names: offer.keptBy.join(", ") })
  if (offer.hold) return reasonText(m, offer.hold.code)
  return m.wrapup_moves()
}

const movable = (s: ArchiveSessionOffer) => s.keptBy.length === 0 && s.hold === null && s.files.length > 0

/** The destination's own refusal, in its words: another volume at its path, not writable, or its reason code. */
function destinationReason(m: Messages, refusal: ItemReason, check: ArchiveDestinationCheck): string {
  if (check.identityMatches === false) return m.wrapup_destination_other_volume()
  if (check.writability.state !== "writable" && check.identityMatches === true) return m.wrapup_destination_not_writable({ detail: check.writability.detail })
  return reasonText(m, refusal.code)
}

/** The destination's volume, identity, free space against the checked sessions, and writability (J28 S2, S3). */
function destinationFacts(m: Messages, check: ArchiveDestinationCheck, needed: number) {
  const { volume, identityMatches, freeBytes, writability } = check
  return [
    { label: m.wrapup_volume(), value: [volume.filesystem, volume.stableId].filter(Boolean).join(" · "), mono: true },
    { label: m.wrapup_volume_identity(), value: identityMatches === null ? m.status_not_checked() : identityMatches ? m.wrapup_identity_matches() : m.wrapup_identity_differs() },
    { label: m.run_check_space(), value: m.wrapup_free_needed({ free: freeBytes === null ? "—" : formatBytes(freeBytes), needed: formatBytes(needed) }) },
    { label: m.import_writable(), value: writability.state === "writable" ? m.import_writable() : writability.state === "not_writable" ? m.import_not_writable() : m.wrapup_writable_unknown() },
  ]
}

/** A kept-View link the archive repoints, with the file it points at. */
interface LinkRow {
  link: KeptViewLink
  file: ArchiveFile
}

// Each Project's own confirmed destination. The open dialog edits a draft of it, so Escape and Cancel discard a change;
// only Archive writes it. The global Default stays the library's; this only overrides it for one Project.
// shortcut: held for the window's life only, not across restarts; persist it if a journey needs that.
const projectDestinations = new Map<string, string>()

/** Forget every Project's destination choice (tests). */
export function resetArchiveChoices() {
  projectDestinations.clear()
}

function useArchiveAction(header: ProjectHeader, status: WrapUpStatus, enabled: boolean): WrapUpActionView {
  const m = useMessages()
  const durable = useQuery({
    ...closeStatusQuery(header.id),
    enabled: status.lifecycle === "closing",
    refetchInterval: (query) => (query.state.data?.state === "running" ? 2000 : false),
  })
  const client = useQueryClient()
  useEffect(() => {
    if (durable.data?.state === "settled" || durable.data?.state === "stopped") void invalidateProjectReads(client)
  }, [client, durable.data?.state])
  const locations = useQuery({ ...libraryQuery("archiveDestinations"), enabled })
  // The library lists the Active Captures locations an archive can go to, and which is the Default (STO-FR-06).
  const destinations = locations.data ?? []
  const [destination, setDestination] = useState(() => projectDestinations.get(header.id) ?? "")
  // Null keeps every movable session checked until the user unticks one.
  const [ticked, setTicked] = useState<string[] | null>(null)
  // Each opening starts from the confirmed destination and every movable session checked.
  useEffect(() => {
    if (!enabled) return
    setDestination(projectDestinations.get(header.id) ?? "")
    setTicked(null)
  }, [enabled, header.id])
  // Until the user picks one, the Default is preselected (J28 S1, S1a).
  const chosen = destinations.some((l) => l.location.id === destination) ? destination : (destinations.find((l) => l.isDefault)?.location.id ?? "")
  const read = useQuery({ ...libraryQuery("projectWrapUpArchiveReview", header.id, chosen), enabled: enabled && chosen !== "" })
  const review = chosen === "" ? undefined : read.data
  const sessions = useSessionSummaries(review?.sessions.map((s) => s.sessionId) ?? [])
  const run = useCloseRun(header.id)
  const durableState: "running" | "stopped" | "settled" | null = status.lifecycle === "closing" ? (durable.data?.state ?? null) : null
  const progress = status.lifecycle === "closing" && durable.data ? durable.data.state === "settled" ? durable.data.report : durable.data.progress : null
  const closing: ArchiveProgress | "running" | null = run?.phase === "running" || durableState === "running" ? "running" : run?.phase === "settled" && run.result.ok ? run.result.data.archive : progress
  // The checked sessions the archive can move go (all at first); those another Project keeps or a hold stops stay, named.
  const offered = review?.sessions.filter(movable).map((s) => s.sessionId) ?? []
  const picked = ticked === null ? offered : offered.filter((id) => ticked.includes(id))

  const label = m.wrapup_archive_title()
  const blocked = (reason: string, blockers: Blocker[] = []): Action["unavailable"] => ({ action: m.actions_blocked({ action: label }), reason, blockers })
  const target = destinations.find((l) => l.location.id === chosen)?.location
  // A destination the archive can't write to: told by the location itself (offline), or by the review's own
  // destination refusal. A session's own hold (a naming error, a source offline) never blames it (J28 S2).
  const own = review?.destinationRefusal ?? null
  const offline = target !== undefined && target.availability !== "available"
  const reason = offline ? m.wrapup_destination_not_online() : own && review ? destinationReason(m, own, review.destinationCheck) : null
  const refusal = target && reason ? m.wrapup_destination_refused({ name: target.name, reason }) : null
  const archivable = review?.sessions.filter((s) => s.keptBy.length === 0 && s.files.length > 0) ?? []
  const firstHold = archivable.find((s) => s.hold !== null)?.hold ?? null
  // Nothing checked, including nothing archivable: Archive never closes without archiving (STO-FR-13).
  const unmoved = review && picked.length === 0
  const unavailable: Action["unavailable"] = !locations.data
    ? blocked(m.common_loading())
    : destinations.length === 0
      ? blocked(m.wrapup_no_archive_location(), [{ label: m.common_locations(), link: { to: "/settings/locations" } }])
      : chosen === ""
        ? blocked(m.wrapup_choose_destination())
        : !review
          ? blocked(m.common_loading())
          : refusal && (archivable.length > 0 || own)
            ? blocked(refusal, [{ label: m.common_locations(), link: { to: "/settings/locations" } }])
            : unmoved
              ? blocked(offered.length > 0 ? m.wrapup_choose_sessions() : firstHold ? reasonText(m, firstHold.code) : m.wrapup_nothing_to_archive())
              : undefined
  const moves = review ? review.sessions.filter((s) => picked.includes(s.sessionId)).flatMap((s) => s.files) : []
  const confirm: Action = {
    id: "archive",
    label,
    unavailable,
    run: () => {
      if (!review || picked.length === 0) return
      projectDestinations.set(header.id, chosen)
      return startClose(client, {
        projectId: header.id,
        desiredRevision: status.desiredRevision,
        archive: { destination: review.destination, sessions: picked, digest: review.digest },
      })
    },
  }
  // The kept-View links the archive repoints, each from the file's current path to its archive path (J28 S4, D-W111).
  const byAsset = new Map(moves.map((f) => [f.assetId, f]))
  const links: LinkRow[] = (review?.links ?? []).flatMap((link) => {
    const file = byAsset.get(link.assetId)
    return file ? [{ link, file }] : []
  })
  const columns: Column<ArchiveSessionOffer>[] = [
    { id: "session", header: m.project_col_session(), cell: (s) => labelOf(m, sessions, s.sessionId), sortValue: (s) => labelOf(m, sessions, s.sessionId), rowHeader: true, truncate: true },
    { id: "files", header: m.wrapup_col_detail(), cell: (s) => m.wrapup_items({ count: s.files.length }), sortValue: (s) => s.files.length, align: "right" },
    { id: "size", header: m.dialog_col_size(), cell: (s) => formatBytes(s.files.reduce((t, f) => t + f.sizeBytes, 0)), sortValue: (s) => s.files.reduce((t, f) => t + f.sizeBytes, 0), align: "right" },
  ]
  const linkColumns: Column<LinkRow>[] = [
    { id: "link", header: m.wrapup_cleanup_link(), cell: (r) => pathText(r.link.link), sortValue: (r) => pathText(r.link.link), rowHeader: true, truncate: true },
    { id: "project", header: m.project_noun(), cell: (r) => r.link.project, sortValue: (r) => r.link.project, truncate: true },
    { id: "current", header: m.wrapup_link_current(), cell: (r) => pathText(r.file.from), sortValue: (r) => pathText(r.file.from), truncate: true },
    { id: "proposed", header: m.wrapup_link_proposed(), cell: (r) => pathText(r.file.to), sortValue: (r) => pathText(r.file.to), truncate: true },
  ]
  // The sessions that stay, each with why.
  const staying = (review?.sessions ?? []).filter((s) => !movable(s) && s.files.length > 0).map((s) => ({ path: labelOf(m, sessions, s.sessionId), reason: offerStatus(m, s) }))
  const fields = (
    <>
      <SelectField
        label={m.wrapup_destination()}
        value={chosen}
        options={[{ value: "", label: destinations.length === 0 ? m.wrapup_no_archive_location() : m.wrapup_choose_destination() }, ...destinations.map((l) => ({ value: l.location.id, label: l.isDefault ? m.wrapup_destination_default({ name: l.location.name }) : l.location.name }))]}
        onChange={(value) => {
          setDestination(value)
          setTicked(null)
        }}
        disabled={destinations.length === 0}
      />
      {/* shortcut: the library always retires originals to the OS Trash; a keep option waits on astro_plan-zi72k.1. */}
      <SelectField label={m.wrapup_originals()} value="trash" options={[{ value: "trash", label: m.common_move_to_trash() }]} onChange={() => undefined} disabled />
      {review ? <KeyValueList items={destinationFacts(m, review.destinationCheck, moves.reduce((t, f) => t + f.sizeBytes, 0))} /> : null}
      {refusal ? <Notice tone="warning" title={refusal} /> : null}
      {chosen !== "" ? (
        <Reviewed read={read}>
          {(data) => (
            <>
              <BoxTable
                label={m.wrapup_choose_sessions()}
                rows={data.sessions.filter(movable)}
                columns={columns}
                getRowId={(s) => s.sessionId}
                selection={{ selected: picked, onChange: setTicked, rowLabel: (s) => labelOf(m, sessions, s.sessionId) }}
                empty={m.wrapup_nothing_to_archive()}
              />
              <p>{m.wrapup_files_to_archive({ count: formatCount(moves.length) })}</p>
              {moves.length > 0 ? (
                <FileReview
                  groups={[{ label: m.wrapup_archive_moves(), rows: moves.map((f): FileRow => ({ file: pathText(f.from), from: pathText(f.from), to: pathText(f.to), action: "move", size: f.sizeBytes })), defaultOpen: true }]}
                />
              ) : null}
              {links.length > 0 ? <BoxTable label={m.wrapup_link_updates()} rows={links} columns={linkColumns} getRowId={(r) => `${r.link.projectId}:${r.link.generation}:${r.link.seq}`} /> : null}
              <KeptNotice kept={staying} />
            </>
          )}
        </Reviewed>
      ) : null}
    </>
  )
  const closingView = closing !== null ? <ClosingView projectId={header.id} closing={closing} progress={progress} sessionName={(id) => labelOf(m, sessions, id)} /> : null
  return { confirm, fields, closing, closingView }
}

/** Close running (Stop offered), or its archive's outcome per file once it settled or stopped. */
function ClosingView({ projectId, closing, progress, sessionName }: { projectId: string; closing: ArchiveProgress | "running"; progress: ArchiveProgress | null; sessionName: (id: string) => string }) {
  const m = useMessages()
  if (closing === "running") {
    const stop: Action = { id: "stop-archive", label: m.wrapup_stop_archive(), icon: Square, run: () => stopClose(projectId) }
    return (
      <Notice tone="info" title={m.wrapup_closing()}>
        {progress ? <p>{m.operation_progress_count({ done: formatCount(progress.moves.filter((move) => move.outcome !== null).length), total: formatCount(progress.moves.length), unit: m.op_unit_files() })}</p> : null}
        <ActionButton action={stop} />
      </Notice>
    )
  }
  const rows = closing.moves.map((move) => ({
    id: String(move.seq),
    session: sessionName(move.sessionId),
    file: pathText(move.file.to),
    outcome: move.outcome === "archived" ? m.status_done() : move.reason ? reasonText(m, move.reason.code) : move.outcome === null ? m.wrapup_move_pending() : m.wrapup_move_kept(),
  }))
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => r.file, sortValue: (r) => r.file, rowHeader: true, truncate: true },
    { id: "session", header: m.project_col_session(), cell: (r) => r.session, sortValue: (r) => r.session, truncate: true },
    { id: "outcome", header: m.dialog_col_status(), cell: (r) => r.outcome, sortValue: (r) => r.outcome, truncate: true },
  ]
  return (
    <Notice tone={closing.settled ? "info" : "warning"} title={closing.settled ? m.wrapup_archive_settled() : m.wrapup_archive_resumes()}>
      <BoxTable label={m.wrapup_archive_moves()} rows={rows} columns={columns} getRowId={(r) => r.id} />
    </Notice>
  )
}
