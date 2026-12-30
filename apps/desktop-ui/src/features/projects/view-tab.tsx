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
import { Link, useNavigate } from "@tanstack/react-router"
import { Pencil, X } from "lucide-react"
import { useState } from "react"
import { type ApplyReport_Serialize, type GroupKeywords_Serialize, library, type LibraryFailure, type NativePathWire, type ProjectViewSettings_Serialize, type ViewDrift, type ViewMode } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useLocateApplication } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Blocker, Column, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Notice, toast } from "@/components/app/feedback"
import { SegmentedField, SelectField, TextField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { BoxTable } from "@/components/app/box"
import { Refusal } from "@/components/app/refusal"
import { failureMessage, isConflict, readFailureMessage } from "@/components/app/run-result"
import { DetailPage, type DetailSection } from "@/components/templates/detail-page"
import { formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { type Keyword, KEYWORD, keywordText } from "@/lib/keywords"
import { ApplySheet } from "./apply-sheet"
import { LinkChipView, modeFor, useProjectFolder } from "./project-folder"
import { applicationSections, ViewSettingsSummary } from "./view-settings"
import { ViewWait } from "./view-wait"
import { type ApplyRun, cancelApply, dismissApply, retryApply, showLatestApply, useApplyRun } from "./apply-run"
import { ProgressStatus } from "@/components/app/progress-status"
import { stopText } from "./apply-words"
import { usePendingSection } from "./pending-panel"
import { PreviousPanel } from "./previous-panel"
import type { ProjectTabProps } from "./project-page"
import { inputsQuery, isLocked, previousItemsQuery, projectWrite } from "./queries"
import { applyCounts, footprintText, modeText, pathText, phaseText, reasonText } from "./words"
import { pathKey } from "@/lib/native-path"

export function ViewTab({ header, chrome, search, developerMode }: ProjectTabProps) {
  const m = useMessages()
  const navigate = useNavigate()
  const locked = isLocked(header.lifecycle)
  const inputs = useQuery(inputsQuery(header.id))
  const previousRead = useQuery(previousItemsQuery(header.id))
  const previousCount = previousRead.error ? undefined : previousRead.data?.length
  const run = useApplyRun(header.id)
  const [editing, setEditing] = useState(false)
  const [openRefused, setOpenRefused] = useState<OpenRefusal | null>(null)
  const [opened, setOpened] = useState<string | null>(null)
  const desired = inputs.data?.desired
  const pendingSection = usePendingSection(header)
  const client = useQueryClient()
  // Unverified after a refused Open until the bytes return or a new Apply replaces the View (PREP-FR-10); no applied View reads as an error, which shows nothing.
  const viewStatus = useQuery(libraryQuery("projectViewStatus", header.id))
  const unverified = viewStatus.data?.state === "unverified" ? viewStatus.data.drift : null
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const profile = desired?.settings.profileId ? profiles.data?.find((p) => p.id === desired.settings.profileId) : undefined
  const appName = profile?.name ?? null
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
      more: viewMore(m, client, header.id, desired.settings.profileId ?? null, appName, setOpenRefused, setOpened),
      content: (
        <>
          {unverified ? (
            <Refusal
              action={m.view_unverified()}
              reason={unverified.entries.length === 0 ? m.view_open_entries_changed_unnamed() : driftWords(m, unverified).reason}
              blockers={driftWords(m, unverified).blockers}
              listLabel={m.view_open_changed_entries()}
            />
          ) : null}
          {openRefused ? (
            <Refusal
              action={openRefused.action}
              reason={openRefused.reason}
              blockers={openRefused.blockers}
              listLabel={m.view_open_changed_entries()}
              actions={openRefused.locate ? <LocateApplication profileId={openRefused.locate.profileId} name={openRefused.locate.name} /> : undefined}
            />
          ) : null}
          {opened ? <p>{m.view_open_opened({ name: opened })}</p> : null}
          <ViewSettingsSummary settings={desired.settings} />
        </>
      ),
    })
  if (desired) sections.push(...applicationSections(m, profile))
  sections.push(pendingSection)
  sections.push({
    id: "previous",
    title: m.project_previous_title(),
    count: previousCount,
    flush: true,
    content: <PreviousPanel projectId={header.id} locked={locked} />,
  })

  return (
    <>
      <DetailPage {...chrome} title={header.name} sections={sections} />
      {desired && editing ? <ViewSettingsDialog projectId={header.id} opened={desired} keywords={inputs.data?.keywords} onClose={() => setEditing(false)} /> : null}
      {sheetOpen ? <ApplySheet header={header} developerMode={developerMode} onClose={() => setSheet(false)} /> : null}
    </>
  )
}

// ---------------------------------------------------------------------------
// The running or last Apply
// ---------------------------------------------------------------------------

function ApplyRunPanel({ projectId, run, onReview }: { projectId: string; run: ApplyRun; onReview: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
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
    // Reserved is the snapshot: the originals are checked before the build.
    const phase = run.phase === "running" ? (run.progress.phase === "reserved" ? m.view_apply_starting() : phaseText(m, run.progress.phase)) : m.view_apply_starting()
    const counts = run.phase === "running" ? applyCounts(m, run.progress) : null
    return (
      <Notice tone="info" title={canceling ? m.view_apply_canceling() : m.view_apply_running()}>
        {phase ? <ProgressStatus label={phase} {...counts} startedAt={run.phase === "running" ? run.progress.startedAt : null} /> : null}
        {waiting ? <ViewWait waiting={waiting} /> : null}
        {readFailure ? <p>{`${m.view_apply_status_unread()} ${readFailureMessage(m, readFailure)}`}</p> : null}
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
        <Refusal action={m.view_apply_not_started()} reason={failureMessage(m, run.result.failure)} blockers={[]} />
        <ActionButton action={review} />
        <ActionButton action={dismiss} />
      </>
    )
  }
  return <ApplyReportView report={run.result.data} dismiss={dismiss} retry={run.result.data.outcome === "failed" ? () => void retryApply(client, projectId, onReview) : undefined} />
}

/** How a build ended, from its report: applied with its footprint, or failed, canceled or interrupted with why and each file it names. */
function ApplyReportView({ report, dismiss, retry }: { report: ApplyReport_Serialize; dismiss: Action; retry?: () => void }) {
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
            { label: m.view_footprint(), value: footprintText(m, report.footprint) },
            ...(report.correctedValues > 0 ? [{ label: m.view_col_corrected(), value: m.view_corrections_patched({ count: report.correctedValues, n: formatCount(report.correctedValues) }) }] : []),
            ...(movedForeign > 0 ? [{ label: m.project_apply_unplaced(), value: m.view_apply_foreign_moved({ count: movedForeign }) }] : []),
          ]}
        />
      ) : null}
      {failedForeign.length > 0 ? <p>{m.view_apply_foreign_failed({ count: failedForeign.length })}</p> : null}
      {report.keptMissing.map((path) => (
        <p key={pathKey(path)}>{m.op_apply_kept_missing({ path: pathText(path) })}</p>
      ))}
      {failures.length > 0 ? <BoxTable label={m.view_apply_failures()} rows={failures} columns={columns} getRowId={(r) => r.id} /> : null}
      {retry ? <ActionButton action={{ id: "retry-apply", label: m.verb_retry(), run: retry }} /> : null}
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
function viewMore(m: Messages, client: QueryClient, projectId: string, profileId: string | null, appName: string | null, onRefused: (refusal: OpenRefusal | null) => void, onOpened: (name: string | null) => void): MenuItem[] {
  const generic = m.project_open_in({ name: m.view_your_tool() })
  const openIn = async (name: string) => {
    const result = await library.projectViewOpen(projectId)
    // A refused Open records the drift and a later Open that finds the bytes back clears it: read the View's status again.
    void client.invalidateQueries({ queryKey: libraryKey("projectViewStatus", projectId) })
    const reason = result.ok ? null : openRefusal(m, result.failure, projectId, profileId, name)
    onRefused(reason === null ? null : { action: m.actions_blocked({ action: m.project_open_in({ name }) }), ...reason })
    onOpened(result.ok ? name : null)
    // A refusal worded here shows beside the settings; any other failure goes to the generic host.
    return reason === null ? result : undefined
  }
  const open: Action = appName
    ? { id: "open-in", label: m.project_open_in({ name: appName }), run: () => openIn(appName) }
    : { id: "open-in", label: generic, unavailable: { action: m.actions_blocked({ action: generic }), reason: m.view_open_no_application(), blockers: [] }, run: () => undefined }
  const details: MenuItem = {
    id: "apply-details",
    label: m.view_apply_details(),
    run: async () => {
      const shown = await showLatestApply(projectId)
      if (!shown.ok) return shown
      if (shown.data === "none") toast({ message: m.view_apply_details_none() })
    },
  }
  return [open, details, { id: "reveal-view", label: m.view_reveal(), run: () => library.projectViewReveal(projectId) }]
}

/** An Open in refusal shown beside the View settings: the changed entries, when it names them, are its blockers. */
interface OpenRefusal {
  action: string
  reason: string
  blockers: Blocker[]
  /** The application whose executable may be missing: the refusal then offers Settings › Applications to locate it. */
  locate?: { profileId: string; name: string }
}

/**
 * Why Open in was refused, in the Project's words (J24 S10/S10a).
 * `source_unavailable` on the profile covers both an executable that isn't
 * located and a launch the OS refused, so the words name the application and
 * claim no cause. `identity_conflict` on the Project with `drift` names the
 * entries that differ from their Apply snapshot, the first few and a count
 * of the rest (PREP-FR-10); without it (an Apply still running, a change
 * during the check) the words name the View and claim no cause. Null for any
 * other failure.
 */
function openRefusal(m: Messages, failure: LibraryFailure, projectId: string, profileId: string | null, name: string): Omit<OpenRefusal, "action"> | null {
  if (failure.source !== "library") return null
  const { code, identity, drift } = failure.error
  if (code === "source_unavailable" && identity !== null && identity === profileId) return { reason: m.view_open_launch_fails({ name }), blockers: [], locate: { profileId, name } }
  if (code !== "identity_conflict" || identity !== projectId) return null
  if (!drift || drift.entries.length === 0) return { reason: m.view_open_not_confirmed({ name }), blockers: [] }
  return driftWords(m, drift)
}

/** The changed View entries in the Project's words: a count, the first few by path and how many more (PREP-FR-10). */
function driftWords(m: Messages, drift: ViewDrift): { reason: string; blockers: Blocker[] } {
  const count = drift.entries.length + drift.more
  const blockers: Blocker[] = drift.entries.map((entry) => ({ label: pathText(entry) }))
  if (drift.more > 0) blockers.push({ label: m.view_open_changed_more({ n: formatCount(drift.more) }) })
  return { reason: m.view_open_entries_changed({ count, n: formatCount(count) }), blockers }
}

/** Edit View settings…: the application, Symlinks or Copies, and the processing location; each reaches the View on the next Apply. */
function ViewSettingsDialog({ projectId, opened, keywords, onClose }: { projectId: string; opened: { revision: number; settings: ProjectViewSettings_Serialize }; keywords: GroupKeywords_Serialize | undefined; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // The draft is of what the dialog opened on: its revision and keywords never follow a re-read underneath it.
  const [{ revision, settings }] = useState(opened)
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  // The mode the user chose here; none means the Project's own, or the probe's preselection once the folder changes (PREP-FR-23).
  const [chosenMode, setChosenMode] = useState<ViewMode | null>(null)
  const [profileId, setProfileId] = useState(settings.profileId ?? "")
  const [picked, setPicked] = useState<NativePathWire | undefined>(undefined)
  const [pickFailed, setPickFailed] = useState<string | null>(null)
  const folder = useProjectFolder({ projectId, profileId: profileId === "" ? null : profileId, saved: settings.parent, picked, onPick: setPicked })
  const mode = modeFor(settings.mode, chosenMode, folder)
  const parent = folder.parent
  // The keywords the View uses now: this Project's own, else the Settings defaults (PRJ-FR-28).
  const current = settings.keywords ?? keywords
  const [group, setGroup] = useState(current?.group ?? "")
  const [panel, setPanel] = useState(current?.panel ?? "")
  const keywordError = (kind: Keyword, value: string, other: string) => {
    const name = value.trim()
    if (!KEYWORD.test(name)) return m.settings_keyword_invalid({ name: name || "–" })
    return name.toLowerCase() === other.trim().toLowerCase() ? m.settings_keyword_same({ kind: keywordText(m, kind === "group" ? "panel" : "group"), name }) : undefined
  }
  const errors = current ? { group: keywordError("group", group, panel), panel: keywordError("panel", panel, group) } : {}
  // Both keyword problems sit on their own field (FR-046); Save stays enabled and focuses the first.
  // An unusable or still-probing folder has no single control to focus, so it stays standing beside Save.
  const folderBlock = folder.error ?? (folder.blocked ? m.common_loading() : undefined)
  const blockers: Blocker[] = [...(["group", "panel"] as const).flatMap((field) => (errors[field] ? [{ field, label: errors[field] }] : [])), ...(folderBlock ? [{ label: folderBlock }] : [])]
  const choose = async () => {
    const result = await library.libraryPickFolder()
    if (!result.ok) setPickFailed(failureMessage(m, result.failure))
    else if (result.data) {
      setPickFailed(null)
      setPicked(result.data)
    }
  }
  const save: Action = {
    id: "save-view-settings",
    label: m.settings_save(),
    kind: "primary",
    run: async () => {
      const result = await projectWrite(client, () =>
        library.projectSetViewSettings(projectId, revision, { mode, profileId: profileId === "" ? null : profileId, parent, keywords: current ? { group: group.trim(), panel: panel.trim() } : settings.keywords }),
      )
      // A stale draft is never sent again on the new revision: the dialog closes on the re-read and says why.
      if (isConflict(result)) {
        toast({ message: failureMessage(m, result.failure) })
        onClose()
      }
      return result
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_view_settings()} size="md" confirm={save} blockers={blockers}>
      <SelectField
        label={m.apps_col_application()}
        value={profileId}
        options={[{ value: "", label: m.project_view_no_application() }, ...(profiles.data ?? []).map((p) => ({ value: p.id, label: p.name }))]}
        onChange={setProfileId}
      />
      <SegmentedField<ViewMode> label={m.project_view_mode()} value={mode} options={[{ value: "symlinks", label: modeText(m, "symlinks"), disabled: folder.recommendation ? !folder.recommendation.linkSelectable : false }, { value: "copies", label: modeText(m, "copies"), disabled: folder.recommendation ? !folder.recommendation.copyOffered : false }]} onChange={setChosenMode} />
      {folder.recommendation ? <LinkChipView recommendation={folder.recommendation} /> : null}
      <TextField
        label={m.project_view_folder()}
        value={parent ? pathText(parent) : ""}
        placeholder={m.apply_blocker_no_view_folder()}
        onChange={() => undefined}
        readOnly
        mono
        error={pickFailed ?? folder.error ?? folder.defaultNote}
        action={<ActionButton action={{ id: "choose", label: m.verb_choose(), opensDialog: true, run: choose }} />}
      />
      {current ? (
        <>
          <TextField label={keywordText(m, "group")} mono field="group" value={group} onChange={setGroup} error={errors.group} />
          <TextField label={keywordText(m, "panel")} mono field="panel" value={panel} onChange={setPanel} error={errors.panel} />
        </>
      ) : null}
    </FormDialog>
  )
}

/** Locate the application over the View tab, or the Settings page where the shell supplies no overlay. */
function LocateApplication({ profileId, name }: { profileId: string; name: string }) {
  const m = useMessages()
  const Overlay = useLocateApplication()
  return Overlay ? <Overlay profileId={profileId} name={name} /> : <Link to="/settings/applications">{m.settings_locate_named({ name })}</Link>
}
