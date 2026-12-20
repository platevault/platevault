/**
 * Wrap up (065 PRJ-FR-14/15/25/32, 071 STO-FR-01 to 08, 13 to 17; D-W180):
 * one Wrap up… item in the Project menu opens one guided dialog
 * (`wrap-up-flow.tsx`): Clean up, Move to Trash, then Finish; there is no
 * Wrap up stage. Each step holds only the settings it needs and one Proceed.
 * Each step opens on the
 * library's review of its action and its confirm echoes that review (its
 * revision, generation or digest), so a review that moved is refused with
 * `conflict` and re-read, never carried out blind.
 *
 * - Clean up: which intermediates go: the entries still in the installed
 *   View (Copies ticked, Symlinks unticked) and the files `View (previous)/`
 *   holds (unticked). A link is deleted, a copy or leftover goes to the OS
 *   Trash once it re-verifies; anything else stays, named with why.
 * - Move to Trash: which groups go (rejected frames, Processing files,
 *   duplicate copies), each moved whole or not at all.
 * - Finish: Archive, with the destination (the library's Default
 *   preselected) and what happens to the originals (Move to Trash, the
 *   default, retires each to the OS Trash once its copy verifies; Keep
 *   originals leaves them in place; STO-FR-06/07), read Archive and close;
 *   or Close without archive, read Close project, which leaves every file
 *   where it is. Either closes the Project for good.
 *
 * The library runs them in order and records each; the dialog opens at its
 * first unrecorded step, and Back reopens the one before.
 * Confirming with nothing ticked records the step Skipped. A pending
 * change or a running operation holds every step (WrapUpBlocker). A
 * Closing, Closed or Archived Project has no Wrap up item; a running
 * archive shows above the tabs with Stop, and the next start resumes it.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Link } from "@tanstack/react-router"
import { Square } from "lucide-react"
import { Fragment, type ReactNode, useEffect, useState } from "react"
import {
  type ArchiveDestinationCheck,
  type ArchiveEmptyReason,
  type ArchiveProgress,
  type ArchiveFile,
  type ArchiveOriginals,
  type ArchiveSessionOffer,
  type CleanUpEntry,
  type NativePathWire,
  type ItemReason,
  type CleanUpReport,
  CLEAN_UP_PROGRESS_EVENT,
  data,
  failureOf,
  type KeptViewLink,
  library,
  type TrashGroup,
  type TrashGroupOffer,
  type TrashReport,
  type WrapUpStatus,
  type WrapUpStep,
} from "@/api/ipc"
import { useLibraryEvent } from "@/api/events"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import { DigestText, KeyValueList, PathText } from "@/components/app/data"
import { ActionError, announce, Notice, TableSkeleton, toast } from "@/components/app/feedback"
import { FileReview, FileTable } from "@/components/app/confirm-dialog"
import type { Action, Blocker, Column, FileRow, StepLink } from "@/components/app/contracts"
import { SelectField } from "@/components/app/fields"
import { readFailureMessage } from "@/components/app/run-result"
import { startClose, stopClose, useCloseRun } from "./close-run"
import { type Checked, isSelectable, nextSessionId, refused, reviewSession, selectedIds, type Ticks } from "./clean-up-session"
import { useFinishChoice, WrapUpFlowDialog, wrapUpFlowStep } from "./wrap-up-flow"
import { formatBytes, formatCount } from "@/lib/format"
import { operationText } from "./apply-words"
import type { Messages } from "@/lib/i18n"
import { applyPreviewQuery, closeStatusQuery, invalidateProjectReads, isLocked, type ProjectHeader, projectWrite, wrapUpStatusQuery } from "./queries"
import { pathText, reasonText } from "./words"
import { pathKey } from "@/lib/native-path"

/** Why no menu item can run now, with where it is resolved; null while Wrap up opens. */
function wrapUpGate(m: Messages, status: WrapUpStatus, viewLink: StepLink): { reason: string; blockers: Blocker[] } | null {
  const blocker = status.blocker
  if (!blocker || blocker.blocker === "not_open") return null
  if (blocker.blocker === "pending_changes") return { reason: m.flow_wrapup_pending({ count: blocker.count }), blockers: [{ label: m.flow_wrapup_apply_or_discard(), link: viewLink }] }
  return { reason: m.apply_blocker_operation_running({ operation: operationText(m, blocker.kind) }), blockers: [] }
}

/** Wrap up in the Project header: its one menu item (none once the Project is locked), what its steps leave on the page, and its dialog. */
export interface WrapUpChrome {
  item: Action | null
  lead: ReactNode
  dialogs: ReactNode
}

export function useWrapUp(header: ProjectHeader): WrapUpChrome {
  const m = useMessages()
  const read = useQuery(wrapUpStatusQuery(header.id))
  const status: WrapUpStatus = read.data ?? { projectId: header.id, lifecycle: header.lifecycle, desiredRevision: header.revision, blocker: null, records: [], current: null, transitions: [] }
  const locked = isLocked(status.lifecycle)
  const viewLink: StepLink = { to: "/projects/$projectId", params: { projectId: header.id }, search: { stage: "view" } }
  const [open, setOpen] = useState(false)
  const [finish, setFinish] = useFinishChoice(open)
  const gate = wrapUpGate(m, status, viewLink)
  const current = wrapUpFlowStep(status)
  const showing = (step: WrapUpStep) => !locked && open && current === step
  const views: Record<WrapUpStep, WrapUpActionView> = {
    clean_up: useCleanUpAction(header, showing("clean_up")),
    trash: useTrashAction(header, showing("trash")),
    archive: useArchiveAction(header, status, showing("archive") && finish === "archive"),
  }
  const readFailure = read.error ? failureOf(read.error) : null
  const readError = read.error ? (readFailure ? readFailureMessage(m, readFailure) : m.action_failure_unreachable()) : null
  const label = m.wrapup_action()
  const item: Action = {
    id: "wrap-up",
    label,
    opensDialog: true,
    // Until the status reads the item is held with why; a failed read offers Retry on the page.
    unavailable: read.data ? undefined : { action: m.actions_blocked({ action: label }), reason: readError ?? m.common_loading(), blockers: [] },
    run: () => setOpen(true),
  }
  const closing = views.archive.closing
  const lead =
    readError && !read.data ? (
      <ActionError message={readError} onRetry={() => void read.refetch()} />
    ) : closing !== null && closing !== undefined ? (
      <>
        {views.clean_up.result}
        {views.archive.closingView}
      </>
    ) : status.lifecycle === "closing" ? (
      <ClosingNotice projectId={header.id} />
    ) : (
      <>
        {views.clean_up.result}
        {views.trash.result}
      </>
    )
  const dialogs = locked || !read.data ? null : (
    <WrapUpFlowDialog header={header} status={status} open={open} onOpenChange={setOpen} gate={gate} steps={views} finish={finish} onFinishChange={setFinish} />
  )
  // A locked Project has no Wrap up; a Reopen the policy refuses is still shown, with why (J12 S1).
  const reopen = status.transitions.find((t) => t.trigger === "reopen" && t.refusal?.kind === "reopen_off")
  const reopenItem: Action | null =
    locked && reopen ? { id: "reopen", label: m.wrapup_reopen(), unavailable: { action: m.actions_blocked({ action: m.wrapup_reopen() }), reason: m.wrapup_reopen_off(), blockers: [] }, run: () => undefined } : null
  return { item: locked ? reopenItem : item, lead, dialogs }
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
    return <ActionError message={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void read.refetch()} />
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

/** The files a Trash move settled, so the summary names them beside the ones kept. */
function MovedNotice({ moved }: { moved: { path: string }[] }) {
  const m = useMessages()
  if (moved.length === 0) return null
  const columns: Column<(typeof moved)[number]>[] = [{ id: "file", header: m.dialog_col_file(), cell: (r) => r.path, sortValue: (r) => r.path, rowHeader: true, truncate: true }]
  return (
    <Notice tone="info" title={m.wrapup_moved_to_trash({ count: moved.length })}>
      <BoxTable label={m.wrapup_moved_to_trash({ count: moved.length })} rows={moved} columns={columns} getRowId={(r) => r.path} />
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

const entryId = (e: CleanUpEntry) => pathKey(e.path)
const entryText = (e: CleanUpEntry) => pathText(e.path)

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

/** A path cut in the middle so its folder start and its file name both stay readable: `/Astro/Cap…/Light_002.fits`. */
function middleEllipsis(text: string, max = 44): string {
  if (text.length <= max) return text
  const tail = Math.ceil((max - 1) * 0.6)
  return `${text.slice(0, max - 1 - tail)}…${text.slice(text.length - tail)}`
}

/** A digest's first and last 8 characters; the whole one is in the tooltip and behind the Copy button. */
const shortDigest = (digest: string) => (digest.length <= 17 ? digest : `${digest.slice(0, 8)}…${digest.slice(-8)}`)

/**
 * The retained original on record: its path cut in the middle (whole in the tooltip) and a short SHA-256 with a Copy
 * button for the whole one. A leftover an earlier Apply placed names the original it came from without claiming it
 * still matches; with none on record, it says so plainly.
 */
function OriginalCell({ m, entry }: { m: Messages; entry: CleanUpEntry }) {
  const original = entry.retainedOriginal
  if (original.evidence === "missing") return <>{m.wrapup_cleanup_original_missing()}</>
  const full = pathText(original.path)
  const copy: Action = {
    id: "copy-sha256",
    label: m.wrapup_cleanup_copy_sha256(),
    run: async () => {
      await navigator.clipboard.writeText(original.sha256)
      announce(m.wrapup_cleanup_sha256_copied())
    },
  }
  return (
    <>
      {original.evidence === "placed_from" ? m.wrapup_cleanup_original_placed_from() : null}
      <PathText path={middleEllipsis(full)} full={full} />
      <DigestText text={m.wrapup_cleanup_sha256({ digest: shortDigest(original.sha256) })} full={original.sha256} />
      <ActionButton action={copy} size="xs" />
    </>
  )
}

/** What a screen reader hears with the row's checkbox: its path and why it needs a look, when it does. */
function entryLabel(m: Messages, entry: CleanUpEntry): string {
  const detail = usedByText(m, entry) ?? (entry.retainedOriginal.evidence === "missing" ? m.wrapup_cleanup_original_missing() : entry.action.action === "blocked" ? reasonText(m, entry.action.reason.code) : null)
  return detail ? m.wrapup_cleanup_row_label({ path: entryText(entry), detail }) : entryText(entry)
}

function cleanUpSummary(m: Messages, report: CleanUpReport): string {
  const count = (outcome: CleanUpReport["results"][number]["outcome"]["outcome"]) => report.results.filter((r) => r.outcome.outcome === outcome).length
  const done = { deleted: count("deleted"), trashed: count("trashed"), kept: count("kept") }
  const unproven = count("uncertain")
  return unproven > 0 ? m.wrapup_cleanup_done_unproven({ ...done, unproven }) : m.wrapup_cleanup_done(done)
}

/** Where an entry sits: the installed View, or `View (previous)/`; the selection groups by it. */
const entryPlace = (e: CleanUpEntry) => (e.kind.kind === "leftover" ? "previous" : "view")

const isLink = (e: CleanUpEntry) => e.kind.kind === "placed" && e.kind.placement.kind === "symlink"

/** A reviewed entry as the review lists it: the original it relies on, or that it has none. */
function reviewRow(m: Messages, entry: CleanUpEntry, action: FileRow["action"]): FileRow {
  const original = entry.retainedOriginal
  const status = refused(entry)
    ? { label: isLink(entry) ? m.wrapup_cleanup_link_unproven() : reasonText(m, "kept_copy_unproven") }
    : entry.action.action === "blocked"
      ? { label: reasonText(m, entry.action.reason.code) }
      : action === "keep"
        ? undefined
        : { label: original.evidence === "missing" ? m.wrapup_cleanup_original_missing() : m.wrapup_cleanup_original_path({ path: pathText(original.path) }) }
  return { file: entryText(entry), from: entryText(entry), action, size: entry.sizeBytes, status }
}

/** The final review under the selection: what goes to the Trash, which links are deleted, and what stays (STO-FR-04, J27 S7). */
function cleanUpReview(m: Messages, entries: CleanUpEntry[], selected: string[]) {
  const chosen = entries.filter((e) => selected.includes(entryId(e)))
  const kept = entries.filter((e) => !selected.includes(entryId(e)))
  return [
    { label: m.wrapup_cleanup_review_trash(), rows: chosen.filter((e) => !isLink(e)).map((e) => reviewRow(m, e, "trash")) },
    { label: m.wrapup_cleanup_review_delete(), rows: chosen.filter(isLink).map((e) => reviewRow(m, e, "unlink")) },
    { label: m.wrapup_cleanup_review_stay(), rows: kept.map((e) => reviewRow(m, e, "keep")) },
  ]
}

/** The Project-relative folder (`View` or `View (previous)`) a kept entry sits in, under the Project folder, in its encoding. */
function keptFolder(project: NativePathWire, entry: NativePathWire): NativePathWire {
  // The first segment is `View` or `View (previous)` (ASCII), appended to the Project folder's own units.
  const top = entry.display.split(/[\\/]/)[0] ?? "" // pathtext-ok: names the first segment of a wire it builds
  const units = (text: string) => (project.encoding === "windows-utf16" ? Array.from(text, (c) => c.charCodeAt(0)) : [...new TextEncoder().encode(text)])
  const sep = project.encoding === "windows-utf16" ? "\\" : "/"
  const base = project.display.endsWith(sep) ? project.payload : [...project.payload, ...units(sep)] // pathtext-ok: builds a wire
  return { ...project, payload: [...base, ...units(top)], display: `${project.display.replace(/[\\/]+$/, "")}${sep}${top}` } // pathtext-ok: builds a wire
}

/** Each processed entry once Clean up ran: its path and what happened to it, kept ones with why (STO-FR-05, J27 S8). */
function CleanUpResult({ report, projectId }: { report: CleanUpReport | null; projectId: string }) {
  const m = useMessages()
  // Keep files acknowledges the refusal for this run's report only: the files already stay, nothing is recorded (STO-FR-05, STO-AC-03).
  const [keptReport, setKeptReport] = useState<CleanUpReport | null>(null)
  // A volume without a Trash keeps its files: Reveal location opens the folder that holds them (STO-FR-05).
  const noTrash = report?.results.find((r) => r.outcome.outcome === "kept" && r.outcome.reason.code === "trash_unsupported")
  const folder = useQuery({ ...applyPreviewQuery(projectId), enabled: noTrash !== undefined }).data?.projectFolder ?? null
  if (!report || report.results.length === 0 || keptReport === report) return null
  const reveal: Action | null = noTrash && folder ? { id: "reveal-kept", label: m.ds_reveal_location(), run: () => library.libraryReveal(keptFolder(folder, noTrash.path)) } : null
  const keep: Action | null = noTrash ? { id: "keep-files", label: m.wrapup_cleanup_keep_files(), run: () => setKeptReport(report) } : null
  // An entry whose place was not proven names where it was last known, in its reason's detail; nothing is revealed for it.
  // An uncertain `trash_failed` is not a refusal: the move may have completed, so it reads as not confirmed.
  const rows = report.results.map((r) => ({
    path: pathText(r.path),
    outcome:
      r.outcome.outcome === "deleted"
        ? m.wrapup_cleanup_outcome_deleted()
        : r.outcome.outcome === "trashed"
          ? m.wrapup_cleanup_outcome_trashed()
          : r.outcome.outcome === "uncertain"
            ? `${m.library_cleanup_uncertain()} · ${r.outcome.reason.code === "trash_failed" ? m.reason_trash_unconfirmed() : reasonText(m, r.outcome.reason.code)} · ${r.outcome.reason.detail}`
            : reasonText(m, r.outcome.reason.code),
  }))
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => r.path, sortValue: (r) => r.path, rowHeader: true, truncate: true },
    { id: "outcome", header: m.dialog_col_status(), cell: (r) => r.outcome, sortValue: (r) => r.outcome, truncate: true },
  ]
  const title = cleanUpSummary(m, report)
  return (
    <Notice tone={report.results.some((r) => r.outcome.outcome === "kept" || r.outcome.outcome === "uncertain") ? "warning" : "info"} title={title} actions={keep ? <><ActionButton action={keep} />{reveal ? <ActionButton action={reveal} /> : null}</> : undefined}>
      <BoxTable label={title} rows={rows} columns={columns} getRowId={(r) => r.path} />
    </Notice>
  )
}

function useCleanUpAction(header: ProjectHeader, enabled: boolean): WrapUpActionView {
  const m = useMessages()
  const client = useQueryClient()
  // Null keeps the review's own preselection (Copies ticked, Symlinks and leftovers not) until the user ticks; ticks
  // count only against the check they were made on.
  const [ticked, setTicked] = useState<Ticks | null>(null)
  const [report, setReport] = useState<CleanUpReport | null>(null)
  // Rows handled so far while Clean up runs (STO-FR-05); null when it is not running.
  const [running, setRunning] = useState<{ done: number; total: number } | null>(null)
  useLibraryEvent(CLEAN_UP_PROGRESS_EVENT, (event) => {
    if (event.projectId === header.id) setRunning({ done: event.done, total: event.total })
  })
  // Each opening, a remount or a return to the Project included, is its own review session (`clean-up-session.ts`).
  const [opening, setOpening] = useState<number | null>(null)
  const [wasEnabled, setWasEnabled] = useState(false)
  if (enabled !== wasEnabled) {
    setWasEnabled(enabled)
    setOpening(enabled ? nextSessionId() : null)
  }
  const key = libraryKey("projectCleanUpReview", header.id)
  const read = useQuery<Checked>({
    queryKey: [...key, opening],
    queryFn: async () => {
      const review = await data(library.projectCleanUpReview(header.id))
      return { opening: opening ?? 0, check: nextSessionId(), review }
    },
    enabled: enabled && opening !== null,
    // A closed opening's review is never shown again, so it is not kept.
    gcTime: 0,
  })
  const session = reviewSession(opening, read)
  const review = session.state === "checked" ? session.review : undefined
  const offered = review?.entries.filter((e) => isSelectable(session, e)) ?? []
  const selected = selectedIds(session, ticked, entryId)
  const chosen = offered.filter((e) => selected.includes(entryId(e)))
  const label = chosen.length > 0 ? m.wrapup_clean_up() : m.stepflow_skip()
  const confirm: Action = !review
    ? loadingAction(m, "clean-up", label)
    : {
        id: "clean-up",
        label,
        kind: chosen.length > 0 ? "destructive" : undefined,
        run: async () => {
          const result = await projectWrite(client, () => library.projectCleanUp({ projectId: header.id, desiredRevision: review.desiredRevision, generation: review.generation, digest: review.digest, selected: chosen.map((e) => e.path) }))
          setRunning(null)
          if (result.ok) setReport(result.data)
          return result
        },
      }
  const columns: Column<CleanUpEntry>[] = [
    { id: "file", header: m.dialog_col_file(), cell: entryText, sortValue: entryText, rowHeader: true, truncate: true },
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
  const projectFolder = useQuery({ ...applyPreviewQuery(header.id), enabled: enabled && (review?.entries.some((e) => e.kind.kind === "leftover") ?? false) }).data?.projectFolder ?? null
  const fields = (
    <>
      {referenced > 0 ? <Notice tone="info" title={m.wrapup_cleanup_referenced_notice({ count: referenced })} /> : null}
      {running ? <p role="status">{m.wrapup_cleanup_progress({ done: formatCount(running.done), total: formatCount(running.total) })}</p> : null}
      <Reviewed read={{ data: review, error: read.error, fetchStatus: read.fetchStatus, refetch: read.refetch }}>
        {(data) => (
          <>
            {data.entries.length === 0 ? <BoxTable label={m.wrapup_cleanup_view_title()} rows={[]} columns={columns} getRowId={entryId} empty={m.wrapup_offer_view_none()} /> : null}
            {(["view", "previous"] as const).map((place) => {
              const rows = data.entries.filter((e) => entryPlace(e) === place)
              if (rows.length === 0) return null
              const ids = rows.map(entryId)
              const name = m.dialog_group({ label: place === "previous" ? m.project_previous_title() : m.project_tab_view(), count: rows.length, size: formatBytes(rows.reduce((sum, e) => sum + e.sizeBytes, 0)) })
              // Inspect files opens the group's own folder; `View (previous)` sits under the Project folder.
              const inspect: Action | null =
                place === "view"
                  ? { id: "inspect-view", label: m.wrapup_cleanup_inspect(), run: () => library.projectViewReveal(header.id) }
                  : projectFolder
                    ? { id: "inspect-previous", label: m.wrapup_cleanup_inspect(), run: () => library.libraryReveal(keptFolder(projectFolder, { ...projectFolder, display: "View (previous)" })) }
                    : null
              // Each group ticks on its own: its header checkbox selects only its entries (STO-FR-01).
              return (
                <Fragment key={place}>
                  <p>
                    {name} {inspect ? <ActionButton action={inspect} size="xs" /> : null}
                  </p>
                  <BoxTable
                    label={name}
                    rows={rows}
                    columns={columns}
                    getRowId={entryId}
                    selection={{
                      selected: selected.filter((id) => ids.includes(id)),
                      onChange: (inGroup) => session.state === "checked" && setTicked({ check: session.check, ids: [...selected.filter((id) => !ids.includes(id)), ...inGroup] }),
                      rowLabel: (e) => entryLabel(m, e),
                      isSelectable: (e) => isSelectable(session, e),
                    }}
                  />
                </Fragment>
              )
            })}
            <p>{m.wrapup_entries_to_clean({ count: formatCount(chosen.length) })}</p>
            {data.entries.length > 0 ? <FileReview groups={cleanUpReview(m, data.entries, selected)} /> : null}
          </>
        )}
      </Reviewed>
    </>
  )
  return { confirm, fields, result: <CleanUpResult report={report} projectId={header.id} /> }
}

// ---------------------------------------------------------------------------
// Trash
// ---------------------------------------------------------------------------

function groupLabel(m: Messages, group: TrashGroup): string {
  return group === "rejected_frames" ? m.wrapup_offer_rejects() : group === "processing_files" ? m.wrapup_offer_processing_label() : m.wrapup_offer_duplicates_label()
}

/** "Move N rejected frames to Trash (size)": N counts files, as the rows below list them. */
function offerText(m: Messages, offer: TrashGroupOffer): string {
  const count = offer.items.reduce((n, item) => n + item.files.length, 0)
  const args = { count, n: formatCount(count), size: formatBytes(offer.sizeBytes) }
  return offer.group === "rejected_frames" ? m.wrapup_offer_rejected(args) : offer.group === "processing_files" ? m.wrapup_offer_processing(args) : m.wrapup_offer_duplicates(args)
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
            // A step proceeded with nothing ticked reads Skipped in the strip; it moved nothing to report (PRJ-AC-31).
            if (chosen.length > 0) toast({ message: m.wrapup_trash_done({ moved: result.data.moved.length, refused: result.data.refused.length }) })
          }
          return result
        },
      }
  // Each row is the offer as the spec words it: "Move N rejected frames to Trash (size)" (PRJ-FR-15, PRJ-AC-28).
  const columns: Column<TrashGroupOffer>[] = [
    { id: "group", header: m.project_col_kind(), cell: (g) => offerText(m, g), sortValue: (g) => groupLabel(m, g.group), rowHeader: true },
    { id: "refused", header: m.wrapup_refused(), cell: (g) => (g.refused.length > 0 ? m.wrapup_items({ count: g.refused.length }) : "–"), sortValue: (g) => g.refused.length, align: "right" },
  ]
  // What stays: each row's refusals as the review names them; what the Trash move itself left stays on the page.
  const refused = (review?.groups.flatMap((g) => g.refused) ?? []).map((r) => ({ path: pathText(r.path), reason: reasonText(m, r.reason.code) }))
  const gone = (report?.moved ?? []).map((p) => ({ path: pathText(p) }))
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
            {data.protectedMasters.length > 0 ? (
              <Notice tone="info" title={m.wrapup_protected_masters({ count: data.protectedMasters.length })}>
                <ul>
                  {data.protectedMasters.map((p, i) => (
                    <li key={i}>{pathText(p)}</li>
                  ))}
                </ul>
              </Notice>
            ) : null}
            <p>{m.wrapup_files_to_trash({ count: formatCount(chosen.reduce((n, g) => n + trashRows(m, g).length, 0)) })}</p>
            {chosen.length > 0 ? <FileReview groups={chosen.map((g) => ({ label: groupLabel(m, g.group), rows: trashRows(m, g), defaultOpen: true }))} /> : null}
          </>
        )}
      </Reviewed>
      <KeptNotice kept={refused} />
    </>
  )
  return {
    confirm,
    fields,
    result: (
      <>
        <MovedNotice moved={gone} />
        <KeptNotice kept={left} />
      </>
    ),
  }
}

// ---------------------------------------------------------------------------
// Archive (Close project…)
// ---------------------------------------------------------------------------

function offerStatus(m: Messages, offer: ArchiveSessionOffer): string {
  if (offer.keptBy.length > 0) return m.wrapup_stays_used_by({ names: offer.keptBy.join(", ") })
  if (offer.hold) return reasonText(m, offer.hold.code)
  return m.wrapup_moves()
}

/** Why the review offers nothing (J12 S2); a refused destination is told by `refusal`. */
function emptyText(m: Messages, reason: ArchiveEmptyReason, refusal: string | null): string {
  switch (reason.kind) {
    case "no_sessions":
      return m.wrapup_empty_no_sessions()
    case "no_files":
      return m.wrapup_empty_no_files()
    case "destination_refused":
      return refusal ?? m.wrapup_nothing_to_archive()
    case "none_movable":
      return m.wrapup_empty_none_movable({ kept: formatCount(reason.kept), held: formatCount(reason.held) })
  }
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
/** A session's own files, from and to, opened under its row (STO-FR-06). */
function sessionFiles(m: Messages, name: string, offer: ArchiveSessionOffer) {
  return <FileTable label={m.wrapup_archive_session_files({ session: name })} rows={offer.files.map((f): FileRow => ({ file: pathText(f.from), from: pathText(f.from), to: pathText(f.to), action: "move", size: f.sizeBytes }))} />
}

interface LinkRow {
  link: KeptViewLink
  file: ArchiveFile
  sessionId: string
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
  // What becomes of each original once its copy verifies; Move to Trash unless the user picks Keep (STO-FR-06, D-W174).
  const [originals, setOriginals] = useState<ArchiveOriginals>("trash")
  // Each opening starts from the confirmed destination and every movable session checked.
  useEffect(() => {
    if (!enabled) return
    setDestination(projectDestinations.get(header.id) ?? "")
    setTicked(null)
    setOriginals("trash")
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

  // Archive is Wrap up's Finish step, and its confirm reads Archive and close (D-W180).
  const label = m.projects_wrap_up_archive_and_close()
  const blocked = (reason: string, blockers: Blocker[] = []): Action["unavailable"] => ({ action: m.actions_blocked({ action: label }), reason, blockers })
  const target = destinations.find((l) => l.location.id === chosen)?.location
  // A destination the archive can't write to: told by the location itself (offline), or by the review's own
  // destination refusal. A session's own hold (a naming error, a source offline) never blames it (J28 S2).
  const own = review?.destinationRefusal ?? null
  const offline = target !== undefined && target.availability !== "available"
  const reason = offline ? m.wrapup_destination_not_online() : own && review ? destinationReason(m, own, review.destinationCheck) : null
  const refusal = target && reason ? m.wrapup_destination_refused({ name: target.name, reason }) : null
  const archivable = review?.sessions.filter((s) => s.keptBy.length === 0 && s.files.length > 0) ?? []
  const why = review?.emptyReason ? emptyText(m, review.emptyReason, refusal) : null
  // With no stated reason, the first session hold still tells why nothing moves.
  const firstHold = review?.sessions.find((s) => s.files.length > 0 && s.hold)?.hold
  const held = firstHold ? reasonText(m, firstHold.code) : null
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
              ? blocked(offered.length > 0 ? m.wrapup_choose_sessions() : (why ?? held ?? m.wrapup_nothing_to_archive()))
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
        archive: { destination: review.destination, sessions: picked, digest: review.digest, originals },
      })
    },
  }
  // The kept-View links the archive repoints, each from the file's current path to its archive path (J28 S4, D-W111).
  const byAsset = new Map((review?.sessions ?? []).filter((s) => picked.includes(s.sessionId)).flatMap((s) => s.files.map((file) => [file.assetId, { file, sessionId: s.sessionId }] as const)))
  const links: LinkRow[] = (review?.links ?? []).flatMap((link) => {
    const found = byAsset.get(link.assetId)
    return found ? [{ link, ...found }] : []
  })
  // Until a session's name reads, or where two share one, its id names its row and its files.
  const sessionName = (id: string) => {
    const label = labelOf(m, sessions, id)
    return sessions.has(id) && (review?.sessions ?? []).filter((s) => labelOf(m, sessions, s.sessionId) === label).length === 1 ? label : `${label} · ${id}`
  }
  const columns: Column<ArchiveSessionOffer>[] = [
    { id: "session", header: m.project_col_session(), cell: (s) => sessionName(s.sessionId), sortValue: (s) => sessionName(s.sessionId), rowHeader: true, truncate: true },
    { id: "files", header: m.wrapup_col_detail(), cell: (s) => m.wrapup_items({ count: s.files.length }), sortValue: (s) => s.files.length, align: "right" },
    { id: "size", header: m.dialog_col_size(), cell: (s) => formatBytes(s.files.reduce((t, f) => t + f.sizeBytes, 0)), sortValue: (s) => s.files.reduce((t, f) => t + f.sizeBytes, 0), align: "right" },
  ]
  const linkColumns: Column<LinkRow>[] = [
    { id: "link", header: m.wrapup_cleanup_link(), cell: (r) => pathText(r.link.link), sortValue: (r) => pathText(r.link.link), rowHeader: true, truncate: true },
    { id: "project", header: m.project_noun(), cell: (r) => r.link.project, sortValue: (r) => r.link.project, truncate: true },
    { id: "session", header: m.project_col_session(), cell: (r) => labelOf(m, sessions, r.sessionId), sortValue: (r) => labelOf(m, sessions, r.sessionId), truncate: true },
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
      <SelectField
        label={m.wrapup_originals()}
        value={originals}
        options={[
          { value: "trash", label: m.common_move_to_trash() },
          { value: "keep", label: m.wrapup_keep_originals() },
        ]}
        onChange={(value) => setOriginals(value === "keep" ? "keep" : "trash")}
      />
      {destinations.length === 0 && locations.data ? (
        <Link to="/settings/locations" className="text-sm underline underline-offset-2">
          {m.wrapup_add_location()}
        </Link>
      ) : null}
      {review && !offline && review.destinationCheck.identityMatches !== null ? <KeyValueList items={destinationFacts(m, review.destinationCheck, moves.reduce((t, f) => t + f.sizeBytes, 0))} /> : null}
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
                selection={{ selected: picked, onChange: setTicked, rowLabel: (s) => sessionName(s.sessionId) }}
                rowLabel={(s) => sessionName(s.sessionId)}
                expand={{ render: (s) => sessionFiles(m, sessionName(s.sessionId), s), isExpandable: (s) => s.files.length > 0, defaultExpanded: data.sessions.map((s) => s.sessionId) }}
                empty={m.wrapup_nothing_to_archive()}
              />
              {data.emptyReason && data.emptyReason.kind !== "destination_refused" ? <Notice tone="warning" title={why ?? m.wrapup_nothing_to_archive()} /> : null}
              <p>{m.wrapup_files_to_archive({ count: formatCount(moves.length) })}</p>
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
