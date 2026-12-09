/**
 * The Project's View tab (066 VSEL-FR-12 to 21, 069 PREP-FR-01 to 19): the
 * View settings, the Apply this window runs or last ran, the pending changes
 * with their source, and what `View (previous)/` still holds.
 *
 * Every change stays pending until Apply. The Apply sheet (`ApplySheet`,
 * opened by Apply… as `?apply=open`) is built from one `project_apply_preview`
 * read and Apply echoes that read's revision and basis digest: what the user
 * reviewed is what runs, and the library refuses a sheet that went stale
 * with `conflict`. A sheet whose plan changed while it was open says so and
 * shows the latest only on request. Apply stays unavailable while any
 * blocker holds; the sheet lists each with the place it is resolved.
 *
 * A running Apply shows its waiting state (which folder a tool holds and
 * since when, from its durable status) and Cancel; a canceled, failed,
 * stopped or refused Apply is reported as such and never as applied.
 */
import { type QueryClient, useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { CopyCheck, FolderOpen, Pencil, Trash2, Undo2, X } from "lucide-react"
import { useState } from "react"
import { type ApplyReport_Serialize, type Capability, type InputBehavior, type Profile, library, type LibraryFailure, type NativePathWire, type PendingChange_Serialize, type PreviousItem_Serialize, type ProjectDesired_Serialize, type ProjectViewSettings_Serialize, type ViewMode } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { ActionButton } from "@/components/app/actions"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Notice, toast } from "@/components/app/feedback"
import { SegmentedField, SelectField, TextField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { BoxTable } from "@/components/app/box"
import { Refusal } from "@/components/app/refusal"
import { StatusBadge } from "@/components/app/status"
import { failureMessage } from "@/components/app/run-result"
import { DetailPage, type DetailSection } from "@/components/templates/detail-page"
import { formatBytes, formatCount, formatDateTime } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { type ApplyRun, cancelApply, dismissApply, useApplyRun } from "./apply-run"
import { changeSession, changeSource, changeText, sourceText, stopText } from "./apply-words"
import type { ProjectTabProps } from "./project-page"
import { inputsQuery, isLocked, previousItemsQuery, projectWrite } from "./queries"
import { modeText, pathText, reasonText } from "./words"

export function ViewTab({ header, chrome, search, developerMode }: ProjectTabProps) {
  const m = useMessages()
  const navigate = useNavigate()
  const client = useQueryClient()
  const locked = isLocked(header.lifecycle)
  const inputs = useQuery(inputsQuery(header.id))
  const previous = useQuery(previousItemsQuery(header.id))
  const run = useApplyRun(header.id)
  const [editing, setEditing] = useState(false)
  const [openRefused, setOpenRefused] = useState<{ action: string; reason: string } | null>(null)
  const desired = inputs.data?.desired
  const pending = inputs.data?.pending ?? []
  const sessions = useSessionSummaries(pending.flatMap((c) => changeSession(c) ?? []))
  const groupName = (id: string) => desired?.groups.find((g) => g.id === id)?.name ?? m.project_group_missing()
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const appName = desired?.settings.profileId ? (profiles.data?.find((p) => p.id === desired.settings.profileId)?.name ?? null) : null
  const sheetOpen = search.apply === "open" && !locked
  const setSheet = (open: boolean) =>
    void navigate({ to: "/projects/$projectId", params: { projectId: header.id }, search: open ? { stage: "view", apply: "open" } : { stage: "view" }, replace: true })

  const sections: DetailSection[] = []
  if (run) sections.push({ id: "apply-run", title: m.view_apply_run_title(), content: <ApplyRunPanel projectId={header.id} run={run} onReview={() => setSheet(true)} /> })
  if (desired)
    sections.push({
      id: "view-settings",
      title: m.project_view_settings(),
      actions: locked ? [] : [{ id: "edit-view-settings", label: m.view_edit_settings(), icon: Pencil, opensDialog: true, run: () => setEditing(true) }],
      more: viewMore(m, header.id, desired.settings.profileId ?? null, appName, setOpenRefused),
      content: (
        <>
          {openRefused ? <Refusal action={openRefused.action} reason={openRefused.reason} blockers={[]} /> : null}
          <ViewSettingsSummary settings={desired.settings} />
        </>
      ),
    })
  sections.push({
    id: "pending",
    title: m.project_pending_changes(),
    count: pending.length,
    flush: true,
    content: (
      <PendingTable
        projectName={header.name}
        pending={pending}
        sessionName={(id) => labelOf(m, sessions, id)}
        groupName={groupName}
        undo={desired && !locked ? (change) => pendingUndo(m, client, header.name, desired, change) : () => []}
      />
    ),
  })
  sections.push({
    id: "previous",
    title: m.project_previous_title(),
    count: previous.data?.length ?? 0,
    flush: true,
    content: <PreviousTable projectId={header.id} locked={locked} items={previous.data ?? []} />,
  })

  return (
    <>
      <DetailPage {...chrome} title={header.name} sections={sections} />
      {desired && editing ? <ViewSettingsDialog projectId={header.id} opened={desired} onClose={() => setEditing(false)} /> : null}
      {sheetOpen ? <ApplySheet header={header} developerMode={developerMode} onClose={() => setSheet(false)} /> : null}
    </>
  )
}

// ---------------------------------------------------------------------------
// The running or last Apply
// ---------------------------------------------------------------------------

function ApplyRunPanel({ projectId, run, onReview }: { projectId: string; run: ApplyRun; onReview: () => void }) {
  const m = useMessages()
  if (run.phase === "starting" || run.phase === "running") {
    const blocked = (reason: string) => ({ action: m.actions_blocked({ action: m.verb_cancel() }), reason, blockers: [] })
    const canceling = run.phase === "running" && run.cancelRequested
    const cancel: Action = {
      id: "cancel-apply",
      label: m.verb_cancel(),
      icon: X,
      run: () => cancelApply(projectId),
      unavailable: run.phase === "starting" ? blocked(m.view_apply_cancel_not_yet()) : canceling ? blocked(m.view_apply_canceling()) : undefined,
    }
    const waiting = run.phase === "running" ? run.progress.waiting : null
    const readFailure = run.phase === "running" ? run.readFailure : null
    return (
      <Notice tone="info" title={canceling ? m.view_apply_canceling() : m.view_apply_running()}>
        {waiting ? <p>{m.project_apply_waiting({ time: formatDateTime(waiting.since), path: pathText(waiting.held) })}</p> : null}
        {readFailure ? <p>{`${m.view_apply_status_unread()} ${failureMessage(m, readFailure)}`}</p> : null}
        <ActionButton action={cancel} />
      </Notice>
    )
  }
  const dismiss: Action = { id: "dismiss-apply", label: m.verb_close(), run: () => dismissApply(projectId) }
  if (run.phase === "stopped") {
    // Broken off on an error in this session, or stopped by the app closing during it: each says so, never the other.
    return (
      <Notice tone="warning" title={run.error ? m.view_apply_broke_off() : m.view_apply_unsettled()}>
        {run.error ? <p>{failureMessage(m, { source: "library", command: "projectApply", error: run.error })}</p> : null}
        <ActionButton action={dismiss} />
      </Notice>
    )
  }
  if (!run.result.ok) {
    const review: Action = {
      id: "review-apply",
      label: m.view_apply_review_again(),
      opensDialog: true,
      run: () => {
        dismissApply(projectId)
        onReview()
      },
    }
    return (
      <>
        <Refusal action={m.actions_blocked({ action: m.project_apply() })} reason={failureMessage(m, run.result.failure)} blockers={[]} />
        <ActionButton action={review} />
        <ActionButton action={dismiss} />
      </>
    )
  }
  return <ApplyReportView report={run.result.data} dismiss={dismiss} />
}

/** How a build ended, from its report: applied with its footprint, or failed, canceled or interrupted with why and each file it names. */
function ApplyReportView({ report, dismiss }: { report: ApplyReport_Serialize; dismiss: Action }) {
  const m = useMessages()
  const failures = report.failures.map((f, i) => ({ id: String(i), path: pathText(f.path), reason: reasonText(m, f.reason.code) }))
  const columns: Column<(typeof failures)[number]>[] = [
    { id: "path", header: m.dialog_col_file(), cell: (r) => r.path, sortValue: (r) => r.path, rowHeader: true, truncate: true },
    { id: "reason", header: m.dialog_col_status(), cell: (r) => r.reason, sortValue: (r) => r.reason, truncate: true },
  ]
  const movedForeign = report.foreign.filter((f) => f.state === "moved").length
  const failedForeign = report.foreign.filter((f) => f.state === "failed")
  const applied = report.outcome === "applied"
  const title = applied ? m.view_apply_applied() : report.outcome === "canceled" ? m.view_apply_canceled() : report.outcome === "failed" ? m.op_apply_failed() : m.view_apply_unsettled()
  return (
    <Notice tone={applied ? "info" : "warning"} title={title}>
      {report.stop ? <p>{stopText(m, report.stop)}</p> : null}
      {applied ? (
        <KeyValueList
          items={[
            { label: m.view_footprint(), value: report.footprint.frames === 0 ? m.view_footprint_links_only() : `${m.view_footprint_copied({ count: report.footprint.frames, n: formatCount(report.footprint.frames) })} · ${formatBytes(report.footprint.bytes)}` },
            ...(report.correctedValues > 0 ? [{ label: m.view_col_corrected(), value: m.view_corrections_patched({ count: report.correctedValues, n: formatCount(report.correctedValues) }) }] : []),
            ...(movedForeign > 0 ? [{ label: m.project_apply_unplaced(), value: m.view_apply_foreign_moved({ count: movedForeign }) }] : []),
          ]}
        />
      ) : null}
      {failedForeign.length > 0 ? <p>{m.view_apply_foreign_failed({ count: failedForeign.length })}</p> : null}
      {report.keptMissing.map((path) => (
        <p key={pathText(path)}>{m.op_apply_kept_missing({ path: pathText(path) })}</p>
      ))}
      {failures.length > 0 ? <BoxTable label={m.view_apply_failures()} rows={failures} columns={columns} getRowId={(r) => r.id} /> : null}
      <ActionButton action={dismiss} />
    </Notice>
  )
}

// ---------------------------------------------------------------------------
// View settings
// ---------------------------------------------------------------------------

/**
 * Open in and Reveal View (PREP-FR-10). Open re-verifies the applied View and
 * starts the Project's application on it; the library refuses an unlocated
 * executable or a changed entry, and the refusal shows beside the trigger.
 * Without an application, Open in is unavailable and names why.
 */
function viewMore(m: Messages, projectId: string, profileId: string | null, appName: string | null, onRefused: (refusal: { action: string; reason: string } | null) => void): MenuItem[] {
  const generic = m.project_open_in({ name: m.view_your_tool() })
  const openIn = async (name: string) => {
    const result = await library.projectViewOpen(projectId)
    const reason = result.ok ? null : openRefusal(m, result.failure, projectId, profileId, name)
    onRefused(reason === null ? null : { action: m.actions_blocked({ action: m.project_open_in({ name }) }), reason })
    // A refusal worded here shows beside the settings; any other failure goes to the generic host.
    return reason === null ? result : undefined
  }
  const open: Action = appName
    ? { id: "open-in", label: m.project_open_in({ name: appName }), run: () => openIn(appName) }
    : { id: "open-in", label: generic, unavailable: { action: m.actions_blocked({ action: generic }), reason: m.view_open_no_application(), blockers: [] }, run: () => undefined }
  return [open, { id: "reveal-view", label: m.view_reveal(), run: () => library.projectViewReveal(projectId) }]
}

/**
 * Why Open in was refused, in the Project's words (J24 S10/S10a). The
 * library's refusals carry no typed reason: `source_unavailable` on the
 * profile covers both an executable that isn't located and a launch the OS
 * refused, and `identity_conflict` on the Project covers changed entries, an
 * Apply still running and a change during the check. So the words name the
 * application or the View and claim no cause (backend gap astro_plan-cdowl).
 * Null for any other failure.
 */
function openRefusal(m: Messages, failure: LibraryFailure, projectId: string, profileId: string | null, name: string): string | null {
  if (failure.source !== "library") return null
  const { code, identity } = failure.error
  if (code === "source_unavailable" && identity !== null && identity === profileId) return m.view_open_launch_fails({ name })
  if (code === "identity_conflict" && identity === projectId) return m.view_open_not_confirmed({ name })
  return null
}

/** The capabilities J23 S8 lists, each with the words of its row. */
const EVIDENCE: readonly { capability: Capability; label: (m: Messages) => string }[] = [
  { capability: "input", label: (m) => m.view_evidence_input() },
  { capability: "layout", label: (m) => m.view_evidence_layout() },
  { capability: "configuration", label: (m) => m.view_evidence_configuration() },
]

/**
 * The application's recorded evidence per capability (PREP-FR-01, J23 S8):
 * each proof's own text, Unverified where none is recorded, and Not
 * supported for a generic application's configuration, which has no profile
 * to configure (PREP-FR-02). Nothing is claimed without a proof.
 */
function evidenceRows(m: Messages, profile: Profile): { label: string; value: string }[] {
  const proofs = profile.capabilityEvidence.proofs ?? []
  return EVIDENCE.map(({ capability, label }) => {
    const proof = proofs.filter((p) => p.capability === capability).map((p) => p.evidence)
    const value = proof.length > 0 ? proof.join(" · ") : capability === "configuration" && profile.kind === "generic" ? m.location_links_none() : m.status_unverified()
    return { label: label(m), value }
  })
}

const WRITE_STATUS: Record<InputBehavior, "read-only" | "write-prone" | "unknown"> = { read_only: "read-only", write_prone: "write-prone", unknown: "unknown" }

function ViewSettingsSummary({ settings }: { settings: ProjectViewSettings_Serialize }) {
  const m = useMessages()
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const profile = settings.profileId ? profiles.data?.find((p) => p.id === settings.profileId) : undefined
  return (
    <KeyValueList
      items={[
        { label: m.apps_col_application(), value: profile?.name ?? m.project_view_no_application() },
        // An application with no evidence reads as unknown, never as read-only (PREP-FR-02, PREP-AC-11).
        ...(profile ? [{ label: m.view_input_writes(), value: <StatusBadge kind="write" value={WRITE_STATUS[profile.capabilityEvidence.inputBehavior ?? "unknown"]} /> }] : []),
        ...(profile ? evidenceRows(m, profile) : []),
        { label: m.project_view_mode(), value: modeText(m, settings.mode) },
        { label: m.project_view_location(), value: settings.parent ? pathText(settings.parent) : m.apply_refused_no_folder(), mono: settings.parent !== null },
      ]}
    />
  )
}

/** Edit View settings…: the application, Symlinks or Copies, and the processing location; each reaches the View on the next Apply. */
function ViewSettingsDialog({ projectId, opened, onClose }: { projectId: string; opened: { revision: number; settings: ProjectViewSettings_Serialize }; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // The draft is of what the dialog opened on: its revision and keywords never follow a re-read underneath it.
  const [{ revision, settings }] = useState(opened)
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const [mode, setMode] = useState<ViewMode>(settings.mode)
  const [profileId, setProfileId] = useState(settings.profileId ?? "")
  const [parent, setParent] = useState<NativePathWire | null>(settings.parent)
  const [pickFailed, setPickFailed] = useState<string | null>(null)
  const choose = async () => {
    const picked = await library.libraryPickFolder()
    if (!picked.ok) setPickFailed(failureMessage(m, picked.failure))
    else if (picked.data) {
      setPickFailed(null)
      setParent(picked.data)
    }
  }
  const save: Action = {
    id: "save-view-settings",
    label: m.settings_save(),
    kind: "primary",
    run: async () => {
      const result = await projectWrite(client, () =>
        library.projectSetViewSettings(projectId, revision, { mode, profileId: profileId === "" ? null : profileId, parent, keywords: settings.keywords }),
      )
      // A stale draft is never sent again on the new revision: the dialog closes on the re-read and says why.
      if (!result.ok && result.failure.source === "library" && result.failure.error.code === "conflict") {
        toast({ message: failureMessage(m, result.failure) })
        onClose()
      }
      return result
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_view_settings()} size="md" confirm={save}>
      <SelectField
        label={m.apps_col_application()}
        value={profileId}
        options={[{ value: "", label: m.project_view_no_application() }, ...(profiles.data ?? []).map((p) => ({ value: p.id, label: p.name }))]}
        onChange={setProfileId}
      />
      <SegmentedField<ViewMode> label={m.project_view_mode()} value={mode} options={[{ value: "symlinks", label: modeText(m, "symlinks") }, { value: "copies", label: modeText(m, "copies") }]} onChange={setMode} />
      <TextField
        label={m.project_view_location()}
        value={parent ? pathText(parent) : ""}
        placeholder={m.apply_refused_no_folder()}
        onChange={() => undefined}
        readOnly
        mono
        error={pickFailed ?? undefined}
        action={<ActionButton action={{ id: "choose", label: m.verb_choose(), opensDialog: true, run: choose }} />}
      />
    </FormDialog>
  )
}

// ---------------------------------------------------------------------------
// Pending changes
// ---------------------------------------------------------------------------

interface PendingRow {
  id: string
  change: string
  source: string
  sessionId: string | null
  undo: MenuItem[]
}

/**
 * How a pending change is taken back before Apply (J25 S4, D-W109). The
 * Project's own addition and group move offer Discard, written as the
 * inverse edit at the read revision; a move whose group is gone offers none.
 * A calibration change came from the session's calibration, so it offers no
 * Discard, only Remove from Project. A change from the Library offers none:
 * it is resolved in the Library.
 * shortcut: inverse edits for two kinds only; other Project edits get Discard once the library discards any change from its basis.
 */
function pendingUndo(m: Messages, client: QueryClient, projectName: string, desired: ProjectDesired_Serialize, change: PendingChange_Serialize): MenuItem[] {
  const { projectId, revision } = desired
  switch (change.change) {
    case "session_added":
      return [{ id: "discard", label: m.project_discard(), icon: Undo2, run: () => projectWrite(client, () => library.projectRemoveSessions(projectId, revision, [change.sessionId])) }]
    case "session_moved":
      return desired.groups.some((g) => g.id === change.fromGroup)
        ? [{ id: "discard", label: m.project_discard(), icon: Undo2, run: () => projectWrite(client, () => library.projectMoveSessions(projectId, revision, [change.sessionId], change.fromGroup)) }]
        : []
    case "calibration_changed":
      return [
        {
          id: "remove-session",
          label: m.project_remove_session(),
          icon: Trash2,
          kind: "destructive",
          confirm: { title: m.project_remove_sessions_title({ count: 1, project: projectName }), summary: m.project_remove_session_summary(), confirm: { label: m.project_remove(), kind: "destructive" } },
          run: () => projectWrite(client, () => library.projectRemoveSessions(projectId, revision, [change.sessionId])),
        },
      ]
    default:
      return []
  }
}

function PendingTable({
  projectName,
  pending,
  sessionName,
  groupName,
  undo,
}: {
  projectName: string
  pending: readonly PendingChange_Serialize[]
  sessionName: (id: string) => string
  groupName: (id: string) => string
  undo: (change: PendingChange_Serialize) => MenuItem[]
}) {
  const m = useMessages()
  const navigate = useNavigate()
  const rows: PendingRow[] = pending.map((change, i) => ({ id: String(i), change: changeText(m, change, sessionName, groupName), source: sourceText(m, changeSource(change)), sessionId: changeSession(change), undo: undo(change) }))
  const open = (r: PendingRow) => (r.sessionId ? void navigate({ to: "/sessions/$sessionId", params: { sessionId: r.sessionId } }) : undefined)
  const columns: Column<PendingRow>[] = [
    { id: "change", header: m.dialog_changes(), cell: (r) => r.change, sortValue: (r) => r.change, rowHeader: true, truncate: true },
    { id: "source", header: m.project_change_source(), cell: (r) => r.source, sortValue: (r) => r.source },
  ]
  return (
    <BoxTable
      label={m.project_pending_changes_of({ name: projectName })}
      rows={rows}
      columns={columns}
      getRowId={(r) => r.id}
      rowLabel={(r) => r.change}
      rowActions={(r) => [...(r.sessionId ? [{ id: "open-session", label: m.project_open_session(), run: () => open(r) }] : []), ...r.undo]}
      empty={m.project_no_pending_changes()}
    />
  )
}

// ---------------------------------------------------------------------------
// View (previous)/
// ---------------------------------------------------------------------------

function previousReason(m: Messages, item: PreviousItem_Serialize): string {
  if (item.review === "kept") return m.project_previous_kept()
  switch (item.reason) {
    case "changed_copy":
      return m.project_previous_changed()
    case "unverified_copy":
      return m.project_previous_unverified()
    case "unticked_file":
      return m.project_previous_unplaced()
    case "unverified_link":
      return m.view_previous_unverified_link()
  }
}

function previousActions(m: Messages, client: QueryClient, projectId: string, item: PreviousItem_Serialize): MenuItem[] {
  const review = (resolution: "kept" | "moved" | "trashed") => () => projectWrite(client, () => library.projectReviewPreviousItem(projectId, item.path, resolution))
  const name = pathText(item.path)
  return [
    ...(item.review === "kept" ? [] : [{ id: "keep", label: m.status_keep(), icon: CopyCheck, run: review("kept") }]),
    { id: "move", label: m.project_previous_move(), icon: FolderOpen, run: review("moved") },
    {
      id: "trash",
      label: m.common_move_to_trash(),
      icon: Trash2,
      kind: "destructive",
      confirm: { title: m.common_trash_named_title({ name }), groups: [{ label: m.project_previous_title(), rows: [{ file: name, from: name, action: "trash", size: 0, sha256: item.evidence.sha256 ?? undefined }], defaultOpen: true }], confirm: { label: m.common_move_to_trash(), kind: "destructive" } },
      run: review("trashed"),
    },
  ]
}

function PreviousTable({ projectId, locked, items }: { projectId: string; locked: boolean; items: readonly PreviousItem_Serialize[] }) {
  const m = useMessages()
  const client = useQueryClient()
  const columns: Column<PreviousItem_Serialize>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => pathText(r.path), sortValue: (r) => pathText(r.path), rowHeader: true, truncate: true },
    { id: "reason", header: m.dialog_col_status(), cell: (r) => previousReason(m, r), sortValue: (r) => previousReason(m, r), truncate: true },
  ]
  return (
    <BoxTable
      label={m.project_previous_title()}
      rows={[...items]}
      columns={columns}
      getRowId={(r) => pathText(r.path)}
      rowLabel={(r) => pathText(r.path)}
      rowActions={(r) => (locked ? [] : previousActions(m, client, projectId, r))}
      empty={m.view_previous_empty()}
    />
  )
}
