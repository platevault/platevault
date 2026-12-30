/**
 * The Project's Sessions tab (065 PRJ-FR-07/08/19/27 to 31, 066 VSEL-FR-02,
 * 10, 15): its groups, the whole sessions each holds, the sessions it may
 * add, its goals per subject or mosaic panel, and its subjects and rigs.
 *
 * Membership is whole sessions (PRJ-FR-19): a session joins, moves between
 * groups of its own rig, or leaves, all its frames with it. Groups are the
 * library's: by rig and framing, or the user's, with a folder each and
 * optionally a mosaic panel (PRJ-FR-29). Every edit echoes the revision
 * `project_inputs` read and lands as a pending change until Apply; a stale
 * one is refused and the tab re-reads. Selection lives in this page, which
 * remounts per Project, so a bulk action never acts on another Project's
 * ticks (astro-plan-409cm.9).
 *
 * Subjects, rigs and goals are listed from what the library reports.
 * Subjects and rigs… replaces both lists against the Project record
 * (subjects-rigs-dialog.tsx); goal edits still wait for the goal dialogs and
 * say so.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { Eye, FolderPlus, LayoutGrid, Pencil, Plus, Scissors, Trash2 } from "lucide-react"
import { Fragment, type ReactNode, useRef, useState } from "react"
import { type ActionResult, type ConfirmAndAdded, type GoalProgress, library, type ProjectCapture_Serialize, type ProjectDesired_Serialize, type ProjectGroup, type HeldFrame, type ProjectInputs_Serialize, type ProjectSessionMember, type ProjectSuggestion, type ProjectWarning, type SessionSummary, type SubjectDeadlineProgress, type SubjectProgress } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { DuplicatesBadge } from "@/components/domain/duplicates-badge"
import { nightsLeftText } from "@/components/domain/deadline-fields"
import { Box, BoxTable } from "@/components/app/box"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { DataTable } from "@/components/app/data-table"
import { KeyValueList } from "@/components/app/data"
import { ActionButton } from "@/components/app/actions"
import { ActionError, Notice, type PageNotice, TableSkeleton } from "@/components/app/feedback"
import { SelectField, SwitchField, TextField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { reversible } from "@/components/app/reversible"
import { readFailureMessage } from "@/components/app/run-result"
import { DetailPage, type DetailSection } from "@/components/templates/detail-page"
import { failureOf } from "@/api/ipc"
import { formatCount, formatDateTime, formatHours, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import type { ProjectTabProps } from "./project-page"
import { inputsQuery, invalidateProjectReads, isLocked, missingInputs, type ProjectHeader, type ProjectRecord, progressQuery, projectWrite, rigQuery, useProjectRecord } from "./queries"
import { GoalsDialog } from "./goals-dialog"
import { type FrameChoice, HeldCaptures, overrides, type SetFrameChoices, trashedCaptureKeys } from "./held-captures"
import { HeldStatusCell } from "./held-status-cell"
import { usePendingSection } from "./pending-panel"
import { hasPanelMap, PanelMap } from "./panel-map"
import { PickerSky } from "./picker-sky"
import { SessionPicker } from "./session-picker"
import { chooseFirst, type PickerAdd } from "./session-picker"
import { type FrameCount, type FrameDecision, frameCount, frameDecision, type LiveQuality } from "./sessions-tab-count"
import { candidateNames, firstFree } from "./group-name"
import { SubjectsRigsDialog } from "./subjects-rigs-dialog"

/** Each rig's saved name, read once per rig. */
function useRigNames(rigIds: readonly string[]): { rigName: (rigId: string) => string; rigKnown: (rigId: string) => boolean } {
  const m = useMessages()
  const unique = [...new Set(rigIds)]
  const reads = useQueries({ queries: unique.map((id) => rigQuery(id)) })
  // The column label stands in for display only; a saved name needs the real one (rigKnown).
  const saved = (rigId: string) => reads[unique.indexOf(rigId)]?.data?.equipment.name
  return { rigName: (rigId) => saved(rigId) ?? m.project_col_rig(), rigKnown: (rigId) => saved(rigId) !== undefined }
}

export function SessionsTab({ header, chrome }: ProjectTabProps) {
  const m = useMessages()
  const inputs = useQuery(inputsQuery(header.id))
  let fallback: DetailSection | null = null
  if (inputs.error) {
    const failure = failureOf(inputs.error)
    fallback = { id: "sessions-error", title: m.project_tab_sessions(), content: <ActionError message={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void inputs.refetch()} /> }
  } else if (!inputs.data) fallback = { id: "sessions-loading", title: m.project_tab_sessions(), content: <TableSkeleton rows={4} columns={4} label={m.common_loading()} /> }
  // One body in every state, so the header (and a menu open in it) stays mounted while the inputs load.
  return <SessionsBody header={header} chrome={chrome} inputs={fallback ? undefined : inputs.data} fallback={fallback} />
}

function SessionsBody({ header, chrome, inputs, fallback }: { header: ProjectHeader; chrome: ProjectTabProps["chrome"]; inputs: ProjectInputs_Serialize | undefined; fallback: DetailSection | null }) {
  const m = useMessages()
  const desired = inputs?.desired
  const locked = desired ? isLocked(desired.lifecycle) : false
  const record = useProjectRecord(header.id)
  const progress = useQuery(progressQuery(header.id))
  const groups = desired?.groups ?? []
  const members = desired?.sessions ?? []
  const suggestions = inputs?.suggestions ?? []
  const { rigName, rigKnown } = useRigNames([...(record.state === "ready" ? record.project.rigIds : []), ...groups.map((g) => g.rigId), ...suggestions.map((s) => s.rigId)])
  const sessions = useSessionSummaries([...members.map((s) => s.sessionId), ...suggestions.map((s) => s.sessionId)])
  const sessionName = (id: string) => labelOf(m, sessions, id)
  const sessionSummary = (id: string) => sessions.get(id)
  const groupName = (id: string) => groups.find((g) => g.id === id)?.name ?? m.project_group_missing()
  const subjectName = (subjectId: string): string => {
    if (record.state === "ready") {
      const subject = record.project.subjects.find((s) => s.id === subjectId)
      if (subject) return subject.name ?? subject.designation
    }
    // One subject is unambiguous without the record.
    return header.subjects.length === 1 ? header.subjects[0]! : m.project_unknown_subject()
  }
  const pendingSection = usePendingSection(header)
  const [dialog, setDialog] = useState<Dialog | null>(null)
  const [sky, setSky] = useState(false)
  const writes = useWrites(header.id, desired?.revision ?? 0)
  const details = useQueries({ queries: members.map((s) => libraryQuery("librarySession", s.sessionId)) })
  const liveBySession = new Map<string, (capture: ProjectCapture_Serialize) => LiveQuality>()
  members.forEach((s, i) => {
    const detail = details[i]?.data?.detail
    if (!detail) return
    const live = new Set(detail.assets.filter((a) => a.availability !== "trashed" && a.availability !== "retired").map((a) => a.id))
    // shortcut: a member's quality covers all its copies, trashed ones too; per-live-copy quality needs a Library read that returns it.
    liveBySession.set(s.sessionId, (capture) => {
      if (!capture.copies.some((c) => live.has(c.assetId))) return null
      return detail.members.find((mem) => capture.copies.some((c) => mem.copies.includes(c.assetId)))?.applicableQuality ?? null
    })
  })
  const liveQuality: SectionContext["liveQuality"] = (sessionId) => liveBySession.get(sessionId)
  if (fallback || !inputs || !desired) {
    return (
      <>
        <DetailPage {...chrome} title={header.name} sections={fallback ? [fallback] : []} />
        {null}
      </>
    )
  }
  const progressNotes = progress.error ? (
    <ActionError message={m.project_goals_read_failed()} onRetry={() => void progress.refetch()} />
  ) : (
    (progress.data?.warnings ?? []).flatMap((w) =>
      w.kind === "exposure_mismatch"
        ? [
            <Notice
              key={`${w.targetId}/${w.rigId}/${w.channel ?? ""}`}
              tone="warning"
              title={m.project_warning_exposure_mismatch({ subject: w.subjectId === null ? m.project_unknown_subject() : subjectName(w.subjectId), rig: rigName(w.rigId), channel: w.channel ?? "–", lights: w.lightExposures.join(", "), darks: w.darkExposures.join(", ") })}
            />,
          ]
        : [],
    )
  )
  const ctx: SectionContext = { m, header, desired, heldFrames: inputs.heldFrames, locked, record, rigName, rigKnown, sessionName, sessionSummary, groupName, writes, open: setDialog, liveQuality, sky, setSky }

  const sections: DetailSection[] = [
    goalsSection(ctx, progress.data?.goals ?? [], progress.data?.subjects ?? [], subjectName, progressNotes, Boolean(progress.error), progress.data?.deadlines ?? []),
    ...(hasPanelMap(groups, inputs.panelOffers) ? [panelsSection(ctx, inputs, progress.data?.warnings ?? [], subjectName)] : []),
    groupsSection(ctx, inputs),
    heldSection(ctx),
    pendingSection,
    suggestionsSection(ctx, inputs.suggestions, subjectName),
    subjectsSection(ctx),
  ]
  // A Project with no sessions yet (just created) is offered the sessions that already match it, so it never starts empty.
  const readySuggestions = suggestions.filter((s) => s.blockers.length === 0)
  const offerable = members.length === 0 && readySuggestions.length > 0 && !locked && !missingInputs(m, header)
  const offer: PageNotice | null = offerable
    ? { tone: "info", title: m.project_offer_sessions(), actions: <ActionButton action={{ id: "offer-add-suggested", label: m.project_add_suggested({ count: readySuggestions.length }), icon: Plus, unavailable: writes.adding ? { action: m.actions_blocked({ action: m.project_add_suggested({ count: readySuggestions.length }) }), reason: m.project_add_pending(), blockers: [] } : undefined, run: () => writes.addSessions(readySuggestions) }} /> }
    : null
  if (record.state === "ready" && record.project.notes?.trim()) sections.unshift({ id: "notes", title: m.newproject_notes(), content: record.project.notes })
  return (
    <>
      <DetailPage {...chrome} notice={chrome.notice ?? offer} title={header.name} sections={sections} />
      {dialog?.kind === "subjects" ? (
        record.state === "ready" ? <SubjectsRigsDialog project={record.project} onClose={() => setDialog(null)} /> : null
      ) : dialog?.kind === "goals" ? (
        record.state === "ready" ? <GoalsDialog project={record.project} panels={desired.groups.filter((g) => g.panel).map((g) => ({ id: g.id, name: g.name }))} onClose={() => setDialog(null)} /> : null
      ) : dialog?.kind === "picker" ? (
        <SessionPicker
          projectId={header.id}
          projectName={header.name}
          unavailable={locked ? m.project_closed() : missingInputs(m, header)}
          add={writes.addSessions}
          confirmAndAdd={writes.confirmAndAddSessions}
          sky={sky}
          onSky={setSky}
          onClose={() => setDialog(null)}
        />
      ) : dialog?.kind === "frames" ? (
        <FramesDialog ctx={ctx} sessionId={dialog.sessionId} staged={dialog.staged} onClose={() => setDialog(null)} />
      ) : dialog ? (
        <SessionsDialog ctx={ctx} dialog={dialog} onClose={() => setDialog(null)} />
      ) : null}
    </>
  )
}

// ---------------------------------------------------------------------------
// Writes: each echoes the revision the tab read
// ---------------------------------------------------------------------------

interface Writes {
  removeSessions: (sessions: string[]) => Promise<ActionResult<unknown>>
  moveSessions: (sessions: string[], groupId: string) => Promise<ActionResult<unknown>>
  addSessions: (rows: PickerAdd[]) => Promise<ActionResult<unknown>>
  confirmAndAddSessions: (sessions: string[]) => Promise<ActionResult<ConfirmAndAdded>>
  /** True while an add call has not settled, so a second click cannot send the same revision twice. */
  adding: boolean
  createGroup: (rigId: string, name: string, sessions: string[]) => Promise<ActionResult<unknown>>
  splitGroup: (groupId: string, sessions: string[], name: string | null) => Promise<ActionResult<unknown>>
  renameGroup: (groupId: string, name: string) => Promise<ActionResult<unknown>>
  /**
   * `atRevision` writes at a revision newer than the page read: an Undo right after the write it reverts.
   * `name` sets the group's name in the same write; without one, marking names the panel and unmarking keeps the name.
   */
  setPanel: (groupId: string, panel: boolean, atRevision?: number, name?: string) => Promise<ActionResult<ProjectDesired_Serialize>>
  removeGroup: (groupId: string) => Promise<ActionResult<unknown>>
  /** Marks each group as a panel in turn, each write at the revision the last one returned. */
  markPanels: (groupIds: string[]) => Promise<ActionResult<unknown>>
  /** Sets the panel balance band, percent, against the Project record's revision. */
  setBand: (recordRevision: number, percent: number) => Promise<ActionResult<unknown>>
  setFrameChoices: SetFrameChoices
  /** Re-read every Project read, after a write whose answer did not come back. */
  reread: () => Promise<void>
}

function useWrites(projectId: string, revision: number): Writes {
  const client = useQueryClient()
  // The last revision a frames write returned, so a Retry after a partly saved Confirm names it before the re-read lands.
  const latest = useRef({ read: revision, written: revision })
  if (latest.current.read !== revision) latest.current = { read: revision, written: Math.max(revision, latest.current.written) }
  const write = <T,>(call: () => Promise<ActionResult<T>>) => projectWrite(client, call)
  const [adding, setAdding] = useState(false)
  return {
    adding,
    removeSessions: (sessions) => write(() => library.projectRemoveSessions(projectId, revision, sessions)),
    moveSessions: (sessions, groupId) => write(() => library.projectMoveSessions(projectId, revision, sessions, groupId)),
    // Each row carries the admission basis, decision revision and Target the user saw; the library refuses the whole add when one moved since.
    addSessions: (rows) => {
      setAdding(true)
      return write(() => library.projectAddSessions(projectId, revision, rows.map((s) => ({ sessionId: s.sessionId, expected: s.basis, decisionRevision: s.decisionRevision, targetId: s.targetId })), null)).finally(() => setAdding(false))
    },
    confirmAndAddSessions: (sessions) => write(() => library.projectConfirmAndAddSessions(projectId, revision, sessions)),
    createGroup: (rigId, name, sessions) => write(() => library.projectCreateGroup(projectId, revision, rigId, name, sessions)),
    splitGroup: (groupId, sessions, name) => write(() => library.projectSplitGroup(projectId, revision, groupId, sessions, name)),
    renameGroup: (groupId, name) => write(() => library.projectRenameGroup(projectId, revision, groupId, name)),
    setPanel: (groupId, panel, atRevision, name) => write(() => library.projectSetGroupPanel(projectId, atRevision ?? revision, groupId, panel, name ?? null)),
    removeGroup: (groupId) => write(() => library.projectRemoveGroup(projectId, revision, groupId)),
    markPanels: (groupIds) =>
      write(async () => {
        let result: ActionResult<unknown> = { ok: true, data: null }
        let at = revision
        for (const id of groupIds) {
          const reply = await library.projectSetGroupPanel(projectId, at, id, true, null)
          if (!reply.ok) return reply
          at = reply.data.revision
          result = reply
        }
        return result
      }),
    setBand: (recordRevision, percent) => write(() => library.projectSetBalanceBand(projectId, recordRevision, percent)),
    // Each write moves the revision on, so the next batch names the one the last write returned.
    // A failure after a saved batch still refreshes the reads, and each saved batch is reported, so it is never sent again.
    setFrameChoices: (batches, onSaved) =>
      write(async () => {
        let result: ActionResult<unknown> = { ok: true, data: null }
        let savedAny = false
        for (const { captureKeys, choice } of batches) {
          const reply = await library.projectSetFrames(projectId, latest.current.written, captureKeys, choice)
          if (!reply.ok) {
            if (savedAny) await invalidateProjectReads(client)
            return reply
          }
          latest.current.written = reply.data.revision
          savedAny = true
          onSaved(captureKeys, choice)
          result = reply
        }
        return result
      }),
    reread: () => invalidateProjectReads(client),
  }
}

type Dialog = { kind: "rename"; group: ProjectGroup } | { kind: "new-group"; sessions: string[] } | { kind: "split"; group: ProjectGroup; sessions: string[] } | { kind: "subjects" } | { kind: "goals" } | { kind: "picker" } | { kind: "frames"; sessionId: string; staged?: ReadonlyMap<string, FrameChoice> }

interface SectionContext {
  m: Messages
  header: ProjectHeader
  desired: ProjectDesired_Serialize
  /** Each held copy and whether it still stands for a frame (LIB-FR-18). */
  heldFrames: readonly HeldFrame[]
  locked: boolean
  record: ProjectRecord
  rigName: (rigId: string) => string
  /** Whether the rig's saved name has been read: only then may it go into a group name. */
  rigKnown: (rigId: string) => boolean
  sessionName: (sessionId: string) => string
  /** The session's Library summary, or undefined while it is unread. */
  sessionSummary: (sessionId: string) => SessionSummary | undefined
  groupName: (groupId: string) => string
  writes: Writes
  open: (dialog: Dialog) => void
  /** The Library's live quality per light of one session, or undefined while that session's read has not arrived. */
  liveQuality: (sessionId: string) => ((capture: ProjectCapture_Serialize) => LiveQuality) | undefined
  /** Sky coverage, shared with the Add sessions picker. */
  sky: boolean
  setSky: (on: boolean) => void
}

function lockedReason(ctx: SectionContext, label: string): Action["unavailable"] {
  return ctx.locked ? { action: ctx.m.actions_blocked({ action: label }), reason: ctx.m.project_closed(), blockers: [] } : undefined
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

function framingText(m: Messages, group: ProjectGroup): string {
  if (group.origin === "user") return m.project_group_kind_group()
  return group.framing ? m.project_col_framing() : m.project_framing_unknown()
}

function panelsSection(ctx: SectionContext, inputs: ProjectInputs_Serialize, warnings: readonly ProjectWarning[], subjectName: (id: string) => string): DetailSection {
  const { desired, writes, record } = ctx
  const sessionCounts = new Map<string, number>()
  for (const s of desired.sessions) sessionCounts.set(s.groupId, (sessionCounts.get(s.groupId) ?? 0) + 1)
  return {
    id: "panels",
    title: ctx.m.project_panels_title(),
    content: (
      <PanelMap
        groups={desired.groups}
        sessionCounts={sessionCounts}
        offers={inputs.panelOffers}
        warnings={warnings}
        band={record.state === "ready" ? record.project.balanceBandPercent : null}
        locked={ctx.locked}
        subjectName={subjectName}
        groupName={ctx.groupName}
        markPanels={writes.markPanels}
        saveBand={(percent) => (record.state === "ready" ? writes.setBand(record.project.revision, percent) : Promise.resolve({ ok: true, data: null }))}
      />
    ),
  }
}

function groupsSection(ctx: SectionContext, inputs: ProjectInputs_Serialize): DetailSection {
  const { m, desired } = ctx
  const groups = [...desired.groups].sort((a, b) => a.position - b.position)
  const folder = (id: string) => inputs.folders.find((f) => f.groupId === id)?.folder ?? null
  const count = (id: string) => desired.sessions.filter((s) => s.groupId === id).length
  const columns: Column<ProjectGroup>[] = [
    { id: "name", header: m.project_col_group(), cell: (g) => g.name, sortValue: (g) => g.position, rowHeader: true, truncate: true },
    { id: "rig", header: m.project_col_rig(), cell: (g) => ctx.rigName(g.rigId), sortValue: (g) => ctx.rigName(g.rigId), truncate: true },
    { id: "framing", header: m.project_col_framing(), cell: (g) => (g.panel ? m.common_mosaic_panel() : framingText(m, g)), sortValue: (g) => framingText(m, g) },
    { id: "sessions", header: m.nav_sessions(), cell: (g) => formatCount(count(g.id)), sortValue: (g) => count(g.id), align: "right" },
    { id: "folder", header: m.project_col_folder(), cell: (g) => folder(g.id) ?? m.project_group_no_folder(), sortValue: (g) => folder(g.id) ?? "", truncate: true },
  ]
  const rowActions = (g: ProjectGroup): MenuItem[] => {
    if (ctx.locked) return []
    const removeLabel = m.project_group_remove()
    return [
      { id: "rename", label: m.project_group_rename(), icon: Pencil, opensDialog: true, run: () => ctx.open({ kind: "rename", group: g }) },
      g.panel
        ? { id: "unmark-panel", label: m.project_group_unmark_panel(), icon: LayoutGrid, confirm: { title: m.project_group_unmark_title({ name: g.name }), summary: m.project_group_unmark_goals(), confirm: { label: m.project_group_unmark_panel() } }, run: () => ctx.writes.setPanel(g.id, false) }
        : reversible({ id: "mark-panel", label: m.project_group_mark_panel(), icon: LayoutGrid }, () => ctx.writes.setPanel(g.id, true), {
            message: m.project_group_marked_panel({ name: g.name }),
            // The original name goes back in the same revision-checked write: marking renamed the group.
            run: (desired) => ctx.writes.setPanel(g.id, false, desired.revision, g.name),
            reread: ctx.writes.reread,
          }),
      {
        id: "remove-group",
        label: removeLabel,
        icon: Trash2,
        kind: "destructive",
        confirm: { title: m.project_group_remove_title({ name: g.name }), confirm: { label: removeLabel, kind: "destructive" } },
        run: () => ctx.writes.removeGroup(g.id),
      },
    ]
  }
  return {
    id: "groups",
    title: m.project_groups(),
    count: groups.length,
    flush: true,
    content: <BoxTable label={m.project_groups_of({ name: ctx.header.name })} rows={groups} columns={columns} getRowId={(g) => g.id} rowLabel={(g) => g.name} rowActions={rowActions} empty={m.project_no_groups()} />,
  }
}

// ---------------------------------------------------------------------------
// Held sessions
// ---------------------------------------------------------------------------

interface HeldRow {
  member: ProjectSessionMember
  label: string
  captures: ProjectCapture_Serialize[]
  /** Every held light, the Trashed ones included: the frames dialog lists them marked. */
  all: ProjectCapture_Serialize[]
  count: FrameCount
  /** The session's held copies that went to the OS Trash; never part of the live counts. */
  trashed: HeldFrame[]
  /** Each light's decision, in `captures` order. */
  decisions: FrameDecision[]
}

function heldRows(ctx: SectionContext): HeldRow[] {
  return ctx.desired.sessions.map((member) => {
    const all = ctx.desired.captures.filter((c) => c.sessionId === member.sessionId)
    const gone = trashedCaptureKeys(all, ctx.heldFrames)
    // A light whose copies are all Trashed stays listed but is in no count (VSEL-AC-25).
    const captures = all.filter((c) => !gone.has(c.captureKey))
    const live = ctx.liveQuality(member.sessionId)
    const assets = new Set(all.flatMap((c) => c.copies.map((copy) => copy.assetId)))
    const trashed = ctx.heldFrames.filter((h) => h.state === "trashed" && assets.has(h.assetId))
    return { member, label: ctx.sessionName(member.sessionId), captures, all, trashed, count: frameCount(captures, live), decisions: captures.map((c) => frameDecision(c, live?.(c))) }
  })
}

/** A held session's own capture site (PRJ-AC-04); no evidence reads Unknown, never a default. */
export function siteText(m: Messages, site: ProjectSessionMember["site"]): string {
  switch (site.state) {
    case "site":
      return site.name
    case "conflicting":
      return m.project_site_conflicting()
    case "unmatched":
      return m.project_site_unmatched()
    case "unknown":
      return m.status_unknown()
  }
}

function placementText(m: Messages, member: ProjectSessionMember): string {
  return member.placement === "framing_unknown" ? m.project_framing_unknown() : member.placement === "user" ? m.project_group_kind_group() : m.project_col_framing()
}

function heldSection(ctx: SectionContext): DetailSection {
  return { id: "held", title: ctx.m.nav_sessions(), count: ctx.desired.sessions.length, flush: true, content: <HeldBody ctx={ctx} /> }
}

function HeldBody({ ctx }: { ctx: SectionContext }) {
  const [highlighted, setHighlighted] = useState<string | null>(null)
  const placed = ctx.desired.sessions.map((s) => {
    const framing = ctx.sessionSummary(s.sessionId)?.session.framing
    const pointing = framing && framing.raDeg != null && framing.decDeg != null ? { ra: framing.raDeg, dec: framing.decDeg } : null
    return { sessionId: s.sessionId, label: ctx.sessionName(s.sessionId), pointing, footprint: null }
  })
  const markRow = (event: { target: EventTarget }) => {
    const id = (event.target as HTMLElement).closest<HTMLElement>("tr[data-row]")?.dataset.row
    if (id && id !== highlighted && placed.some((p) => p.sessionId === id)) setHighlighted(id)
  }
  // A cancelled scan leaves its marks pending, and the build leaves those lights out (LIB-FR-19), so say why the counts fell.
  const awaiting = heldRows(ctx).reduce((n, r) => n + r.count.awaitingVerification, 0)
  return (
    <>
      {awaiting > 0 ? <Notice tone="info" title={ctx.m.project_frames_await_verification({ count: String(awaiting) })} /> : null}
      <SwitchField label={ctx.m.project_add_sky()} checked={ctx.sky} onChange={ctx.setSky} />
      {ctx.sky ? <PickerSky rows={placed} centre={null} selected={[]} highlighted={highlighted} onHighlight={setHighlighted} /> : null}
      {/* Row to footprint (VSEL-FR-07): a click opens the session, so hover or focus on a row marks its dot. */}
      <div onMouseOver={markRow} onFocus={markRow}>
        <HeldTable ctx={ctx} highlighted={highlighted} />
      </div>
    </>
  )
}

/** `highlighted` is the session the sky view marks (VSEL-FR-07): its row carries `aria-current`, as in the picker. */
function HeldTable({ ctx, highlighted }: { ctx: SectionContext; highlighted: string | null }) {
  const { m } = ctx
  const navigate = useNavigate()
  const [selected, setSelected] = useState<string[]>([])
  const rows = heldRows(ctx)
  const present = selected.filter((id) => rows.some((r) => r.member.sessionId === id))
  const open = (r: HeldRow) => void navigate({ to: "/sessions/$sessionId", params: { sessionId: r.member.sessionId } })
  const columns: Column<HeldRow>[] = [
    { id: "session", header: m.project_col_session(), cell: (r) => r.label, sortValue: (r) => r.label, rowHeader: true, truncate: true },
    { id: "group", header: m.project_col_group(), cell: (r) => ctx.groupName(r.member.groupId), sortValue: (r) => ctx.groupName(r.member.groupId), truncate: true },
    { id: "site", header: m.session_capture_site(), cell: (r) => siteText(m, r.member.site), sortValue: (r) => siteText(m, r.member.site), truncate: true },
    { id: "placement", header: m.project_col_framing(), cell: (r) => placementText(m, r.member), sortValue: (r) => r.member.placement },
    { id: "frames", header: m.goal_frames(), cell: (r) => (
        <>
          <span>{`${formatCount(r.count.included)} / ${formatCount(r.count.total)}`}</span>
          {r.count.unusableExcluded > 0 ? (
            <>
              <br />
              <small>{m.project_unusable_excluded({ count: formatCount(r.count.unusableExcluded) })}</small>
            </>
          ) : null}
          {r.trashed.map((h) => (
            <Fragment key={h.assetId}>
              <br />
              <small data-asset-id={h.assetId}>{m.status_trashed()}</small>
            </Fragment>
          ))}
        </>
      ),
      sortValue: (r) => r.count.included,
      align: "right",
    },
    { id: "duplicates", header: m.sessions_column_duplicates(), align: "right", sortValue: (r) => ctx.sessionSummary(r.member.sessionId)?.duplicates?.copies ?? null, cell: (r) => { const s = ctx.sessionSummary(r.member.sessionId); return s ? <DuplicatesBadge summary={s} /> : "–" } },
    { id: "status", header: m.dialog_col_status(), static: true, cell: (r) => <HeldStatusCell member={r.member} captures={r.captures} /> },
    { id: "added", header: m.project_pending_added(), cell: (r) => formatDateTime(r.member.addedAt), sortValue: (r) => r.member.addedAt },
  ]
  const remove = (ids: string[]): Action => ({
    id: "remove-sessions",
    label: m.project_remove_session(),
    icon: Trash2,
    kind: "destructive",
    unavailable: lockedReason(ctx, m.project_remove_session()),
    confirm: { title: m.project_remove_sessions_title({ count: ids.length, project: ctx.header.name }), confirm: { label: m.project_remove(), kind: "destructive" } },
    run: async () => {
      const result = await ctx.writes.removeSessions(ids)
      if (result.ok) setSelected([])
      return result
    },
  })
  const membersOf = (ids: string[]) => rows.filter((r) => ids.includes(r.member.sessionId)).map((r) => r.member)
  const batchActions = (ids: string[]): MenuItem[] => {
    const members = membersOf(ids)
    const groups = [...new Set(members.map((s) => s.groupId))]
    const rigs = [...new Set(members.map((s) => ctx.desired.groups.find((g) => g.id === s.groupId)?.rigId))]
    const targets = rigs.length === 1 ? ctx.desired.groups.filter((g) => g.rigId === rigs[0] && !(groups.length === 1 && groups[0] === g.id)) : []
    const splitLabel = m.project_split_group()
    const group = groups.length === 1 ? ctx.desired.groups.find((g) => g.id === groups[0]) : undefined
    return [
      {
        submenu: m.project_move_to_group(),
        items: targets.map((g) => ({ id: `move-${g.id}`, label: g.name, run: () => ctx.writes.moveSessions(ids, g.id) })),
      },
      {
        id: "split",
        label: splitLabel,
        icon: Scissors,
        opensDialog: true,
        unavailable: ctx.locked ? lockedReason(ctx, splitLabel) : !group ? { action: m.actions_blocked({ action: splitLabel }), reason: m.project_split_one_group(), blockers: [] } : undefined,
        run: () => (group ? ctx.open({ kind: "split", group, sessions: ids }) : undefined),
      },
      {
        id: "new-group",
        label: m.project_group_new(),
        icon: FolderPlus,
        opensDialog: true,
        unavailable: ctx.locked ? lockedReason(ctx, m.project_group_new()) : rigs.length !== 1 ? { action: m.actions_blocked({ action: m.project_group_new() }), reason: m.project_new_group_one_rig(), blockers: [] } : undefined,
        run: () => ctx.open({ kind: "new-group", sessions: ids }),
      },
      remove(ids),
    ]
  }
  const rowActions = (r: HeldRow): MenuItem[] => {
    const unusable = r.captures.filter((_, i) => r.decisions[i] === "unusable").map((c) => c.captureKey)
    const overridden = r.captures.filter((c) => overrides(c.inclusion)).map((c) => c.captureKey)
    const included = r.captures.filter((_, i) => r.decisions[i] !== "user").map((c) => c.captureKey)
    // Each shortcut opens Frames with its choice staged: nothing is saved before Confirm.
    const stage = (keys: string[], choice: FrameChoice) => () => ctx.open({ kind: "frames", sessionId: r.member.sessionId, staged: new Map(keys.map((k) => [k, choice])) })
    return [
      { id: "open", label: m.project_open_session(), icon: Eye, run: () => open(r) },
      { id: "frames", label: `${m.project_frames_open()}…`, opensDialog: true, run: () => ctx.open({ kind: "frames", sessionId: r.member.sessionId }) },
      ...(ctx.locked
        ? []
        : [
            { separator: true as const },
            ...(unusable.length > 0 ? [{ id: "include-unusable", label: m.project_use_unusable(), opensDialog: true, run: stage(unusable, "include") }] : []),
            ...(overridden.length > 0 ? [{ id: "follow-library", label: m.project_follow_library(), opensDialog: true, run: stage(overridden, "follow_library") }] : []),
            ...(included.length > 0 ? [{ id: "exclude", label: m.project_leave_out_frames(), opensDialog: true, run: stage(included, "exclude") }] : []),
            remove([r.member.sessionId]),
          ]),
    ]
  }
  return (
    <DataTable
      label={m.common_sessions_of({ name: ctx.header.name })}
      rows={rows}
      columns={columns}
      getRowId={(r) => r.member.sessionId}
      rowLabel={(r) => r.label}
      activeRowId={highlighted}
      onRowClick={open}
      rowActions={rowActions}
      selection={ctx.locked ? undefined : { selected: present, onChange: setSelected, rowLabel: (r) => r.label, countLabel: (count) => m.project_sessions_selected({ count }) }}
      batchActions={batchActions}
      groups={{ key: (r) => r.member.groupId, label: (key, inGroup) => `${ctx.groupName(key)} · ${m.project_sessions_count({ count: inGroup.length })}` }}
      scroll="none"
      rowCount={false}
      empty={m.project_no_sessions()}
    />
  )
}

// ---------------------------------------------------------------------------
// Suggestions
// ---------------------------------------------------------------------------

export function admissionText(m: Messages, suggestion: ProjectSuggestion): string {
  const blocker = suggestion.blockers[0]
  if (!blocker) return m.status_ready()
  switch (blocker.blocker) {
    case "project_locked":
      return m.project_closed()
    case "superseded":
      return m.project_blocker_superseded()
    case "not_ready":
      return m.project_blocker_not_ready()
    case "rig_mismatch":
      return m.project_blocker_rig_mismatch()
    case "calibration_unsettled":
      // PRJ-FR-09: every unsettled kind at once, as the session picker words it.
      return chooseFirst(m, blocker.kinds)
  }
}

function suggestionsSection(ctx: SectionContext, suggestions: ProjectSuggestion[], subjectName: (id: string) => string): DetailSection {
  const { m } = ctx
  const missing = missingInputs(m, ctx.header)
  const ready = suggestions.filter((s) => s.blockers.length === 0)
  const addLabel = m.project_add_suggested({ count: ready.length })
  const add: Action = {
    id: "add-suggested",
    label: addLabel,
    icon: Plus,
    unavailable: ctx.locked ? lockedReason(ctx, addLabel) : missing ? { action: m.actions_blocked({ action: addLabel }), reason: missing, blockers: [] } : ready.length === 0 ? { action: m.actions_blocked({ action: addLabel }), reason: m.project_add_none(), blockers: [] } : ctx.writes.adding ? { action: m.actions_blocked({ action: addLabel }), reason: m.project_add_pending(), blockers: [] } : undefined,
    run: () => ctx.writes.addSessions(ready),
  }
  const columns: Column<ProjectSuggestion>[] = [
    { id: "session", header: m.project_col_session(), cell: (s) => ctx.sessionName(s.sessionId), sortValue: (s) => ctx.sessionName(s.sessionId), rowHeader: true, truncate: true },
    { id: "subject", header: m.project_col_subject(), cell: (s) => subjectName(s.subjectId), sortValue: (s) => subjectName(s.subjectId), truncate: true },
    { id: "rig", header: m.project_col_rig(), cell: (s) => ctx.rigName(s.rigId), sortValue: (s) => ctx.rigName(s.rigId), truncate: true },
    { id: "duplicates", header: m.sessions_column_duplicates(), align: "right", sortValue: (s) => ctx.sessionSummary(s.sessionId)?.duplicates?.copies ?? null, cell: (s) => { const summary = ctx.sessionSummary(s.sessionId); return summary ? <DuplicatesBadge summary={summary} /> : "–" } },
    { id: "status", header: m.dialog_col_status(), cell: (s) => admissionText(m, s), sortValue: (s) => s.blockers.length, truncate: true },
  ]
  const rowActions = (s: ProjectSuggestion): MenuItem[] => {
    const label = m.verb_add()
    return [
      {
        id: "add",
        label,
        icon: Plus,
        unavailable: ctx.locked ? lockedReason(ctx, label) : missing ? { action: m.actions_blocked({ action: label }), reason: missing, blockers: [] } : s.blockers.length > 0 ? { action: m.actions_blocked({ action: label }), reason: admissionText(m, s), blockers: [{ label: ctx.sessionName(s.sessionId), link: { to: "/sessions/$sessionId", params: { sessionId: s.sessionId } } }] } : ctx.writes.adding ? { action: m.actions_blocked({ action: label }), reason: m.project_add_pending(), blockers: [] } : undefined,
        run: () => ctx.writes.addSessions([s]),
      },
    ]
  }
  return {
    id: "suggestions",
    title: m.project_suggestions(),
    count: suggestions.length,
    actions: [{ id: "pick-sessions", label: m.project_add_sessions(), opensDialog: true, run: () => ctx.open({ kind: "picker" }) }, add],
    flush: true,
    content: <BoxTable label={m.project_suggestions_of({ name: ctx.header.name })} rows={suggestions} columns={columns} getRowId={(s) => s.sessionId} rowLabel={(s) => ctx.sessionName(s.sessionId)} rowActions={rowActions} empty={m.project_no_suggestions()} />,
  }
}

// ---------------------------------------------------------------------------
// Goals
// ---------------------------------------------------------------------------

function goalLine(m: Messages, progress: GoalProgress): { goal: string; inProject: string; captured: string } {
  const goal = progress.goal
  // The goal's own FWHM limit (PRJ-FR-03, D-W90); Usable goes unsaid, as every goal counts Usable frames only.
  const fwhm = progress.qualityBars.find((c) => c.criterion === "max_fwhm_median")
  const limit = fwhm?.criterion === "max_fwhm_median" && fwhm.maxArcsec !== null ? ` · ${m.domain_quality_max_fwhm({ arcsec: numberText(fwhm.maxArcsec) })}` : ""
  // In project is a subset of captured, so it never reads above it (PRJ-AC-03).
  if (goal.kind === "integration") {
    const captured = progress.captured.seconds ?? 0
    return { goal: formatHours(goal.goalSeconds) + limit, inProject: formatHours(Math.min(progress.inProject.seconds ?? 0, captured)), captured: formatHours(captured) }
  }
  return { goal: formatCount(goal.goalFrames) + limit, inProject: formatCount(Math.min(progress.inProject.frames, progress.captured.frames)), captured: formatCount(progress.captured.frames) }
}

function percent(part: number, whole: number): string {
  return whole > 0 ? `${Math.round((part / whole) * 100)} %` : "–"
}

/** The progress lines above the goal table: one per goal, then one per subject with its weakest panel and channel ratio (PRJ-FR-03, PRJ-AC-07, PRJ-AC-13). */
export function progressLines(ctx: Pick<SectionContext, "m" | "groupName">, goals: GoalProgress[], subjects: SubjectProgress[], subjectName: (id: string) => string, deadlines: SubjectDeadlineProgress[] = []): ReactNode {
  const { m } = ctx
  if (goals.length === 0) return null
  return (
    // A padded Box, so the lines sit inside the card instead of flush against its edge.
    <Box>
      <ul aria-label={m.project_goals_title()}>
        {goals.map((g, i) => {
          const line = goalLine(m, g)
          const label = g.goal.kind === "integration" ? (g.goal.channel ?? "–") : subjectName(g.goal.subjectId)
          const below = g.belowBar
          const belowText = !below ? null : g.goal.kind === "integration" ? ((below.seconds ?? 0) > 0 ? m.project_goal_below_bar_hours({ hours: numberText(Math.round(((below.seconds ?? 0) / 3600) * 100) / 100) }) : null) : below.frames > 0 ? m.project_goal_below_bar_frames({ count: below.frames }) : null
          return (
            <li key={g.goal.id ?? i}>
              <span>{m.project_goal_line({ label, inProject: line.inProject, captured: line.captured, goal: line.goal })}</span>
              {" · "}
              <span>{g.met ? m.project_goal_met() : m.project_goal_unmet()}</span>
              {belowText ? <> {" · "}<span>{belowText}</span></> : null}
            </li>
          )
        })}
      </ul>
      {subjects.map((s) => {
        const name = subjectName(s.subjectId)
        const goalTotal = s.channels.reduce((sum, c) => sum + c.goalSeconds, 0)
        const countedTotal = s.channels.reduce((sum, c) => sum + (c.countedSeconds ?? 0), 0)
        const due = deadlines.find((d) => d.subjectId === s.subjectId)
        return (
          <p key={s.subjectId}>
            {s.complete ? m.project_subject_complete({ subject: name }) : m.project_subject_incomplete({ subject: name })}
            {due ? <> {" · "}{nightsLeftText(m, due)}</> : null}
            {s.weakestGroup ? <> {" · "}{m.project_subject_weakest({ panel: ctx.groupName(s.weakestGroup) })}</> : null}
            {s.channels.length > 1
              ? s.channels.map((c) => (
                  <span key={c.channel ?? ""}>
                    {" · "}
                    {m.project_channel_ratio({ channel: c.channel ?? "–", counted: percent(c.countedSeconds ?? 0, countedTotal), goal: percent(c.goalSeconds, goalTotal) })}
                  </span>
                ))
              : null}
          </p>
        )
      })}
    </Box>
  )
}

function goalsSection(ctx: SectionContext, goals: GoalProgress[], subjects: SubjectProgress[], subjectName: (id: string) => string, notes: ReactNode, readFailed: boolean, deadlines: SubjectDeadlineProgress[]): DetailSection {
  const { m } = ctx
  const rows = goals.map((g, i) => ({ ...g, id: g.goal.id ?? String(i), line: goalLine(m, g) }))
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "subject", header: m.project_col_subject(), cell: (r) => (r.goal.groupId ? `${subjectName(r.goal.subjectId)} · ${ctx.groupName(r.goal.groupId)}` : subjectName(r.goal.subjectId)), sortValue: (r) => subjectName(r.goal.subjectId), rowHeader: true, truncate: true },
    { id: "channel", header: m.project_col_channels(), cell: (r) => ("channel" in r.goal ? (r.goal.channel ?? "–") : "–"), sortValue: (r) => ("channel" in r.goal ? (r.goal.channel ?? "") : "") },
    { id: "goal", header: m.project_goals_title(), cell: (r) => r.line.goal, sortValue: (r) => r.line.goal },
    { id: "in-project", header: m.project_in_project(), cell: (r) => r.line.inProject, sortValue: (r) => r.inProject.frames, align: "right" },
    { id: "captured", header: m.project_captured(), cell: (r) => r.line.captured, sortValue: (r) => r.captured.frames, align: "right" },
    { id: "met", header: m.dialog_col_status(), cell: (r) => (r.met ? m.status_done() : r.unknownForBar > 0 ? m.project_goal_unknown_for_bar({ count: r.unknownForBar }) : "–"), sortValue: (r) => (r.met ? 1 : 0) },
  ]
  const editLabel = m.project_goals_edit()
  const blocked = (reason: string) => ({ action: m.actions_blocked({ action: editLabel }), reason, blockers: [] })
  const { record } = ctx
  return {
    id: "goals",
    title: m.project_goals_title(),
    // A failed read says nothing about the goals, so it shows neither a zero count nor the empty table.
    count: readFailed ? undefined : goals.length,
    // Goals are replaced whole against the Project record's revision, so the edit waits for that read.
    actions: [
      {
        id: "edit-goals",
        label: editLabel,
        icon: Pencil,
        opensDialog: true,
        unavailable: ctx.locked ? blocked(m.project_closed()) : record.state === "unavailable" ? blocked(m.project_record_unavailable()) : record.state === "failed" ? blocked(m.project_record_failed()) : undefined,
        run: () => ctx.open({ kind: "goals" }),
      },
    ],
    flush: true,
    content: (
      <>
        {notes}
        {readFailed ? null : progressLines(ctx, goals, subjects, subjectName, deadlines)}
        {readFailed ? null : <BoxTable label={m.project_goals_of({ name: ctx.header.name })} rows={rows} columns={columns} getRowId={(r) => r.id} empty={m.projects_no_goals()} />}
      </>
    ),
  }
}

// ---------------------------------------------------------------------------
// Subjects and rigs
// ---------------------------------------------------------------------------

function subjectsSection(ctx: SectionContext): DetailSection {
  const { m, header, desired, record } = ctx
  const rigs = record.state === "ready" ? record.project.rigIds : [...new Set(desired.groups.map((g) => g.rigId))]
  const subjects = record.state === "ready" ? record.project.subjects.map((s) => s.name ?? s.designation) : header.subjects
  const editLabel = m.project_edit()
  const blocked = (reason: string) => ({ action: m.actions_blocked({ action: editLabel }), reason, blockers: [] })
  return {
    id: "subjects-rigs",
    title: m.project_subjects_rigs_title(),
    // Both lists are replaced whole against the Project record's revision, so the edit waits for that read.
    actions: [
      {
        id: "edit-subjects",
        label: editLabel,
        icon: Pencil,
        opensDialog: true,
        unavailable: ctx.locked
          ? blocked(m.project_closed())
          : record.state === "unavailable"
            ? blocked(m.project_record_unavailable())
            : record.state === "failed"
              ? blocked(m.project_record_failed())
              : undefined,
        run: () => ctx.open({ kind: "subjects" }),
      },
    ],
    content: (
      <KeyValueList
        items={[
          { label: m.project_subjects(), value: subjects.join(", ") || m.projects_no_subjects() },
          { label: m.project_rigs(), value: rigs.length > 0 ? rigs.map(ctx.rigName).join(", ") : m.project_rigs_count({ count: header.rigCount }) },
        ]}
      />
    ),
  }
}

// ---------------------------------------------------------------------------
// Dialogs: rename, split, new group
// ---------------------------------------------------------------------------

function FramesDialog({ ctx, sessionId, staged, onClose }: { ctx: SectionContext; sessionId: string; staged: ReadonlyMap<string, FrameChoice> | undefined; onClose: () => void }) {
  const row = heldRows(ctx).find((r) => r.member.sessionId === sessionId)
  return row ? <HeldCaptures projectName={ctx.header.name} sessionId={sessionId} sessionLabel={row.label} captures={row.all} heldFrames={ctx.heldFrames} live={ctx.liveQuality(sessionId)} locked={ctx.locked} setFrames={ctx.writes.setFrameChoices} initial={staged} onClose={onClose} /> : null
}

function SessionsDialog({ ctx, dialog, onClose }: { ctx: SectionContext; dialog: Exclude<Dialog, { kind: "subjects" | "goals" | "picker" | "frames" }>; onClose: () => void }) {
  const { m } = ctx
  const rigsOfSelection = dialog.kind === "new-group" ? [...new Set(ctx.desired.sessions.filter((s) => dialog.sessions.includes(s.sessionId)).map((s) => ctx.desired.groups.find((g) => g.id === s.groupId)?.rigId ?? ""))] : []
  const [rigId, setRigId] = useState(rigsOfSelection[0] ?? "")
  // Untouched until the user types: the offered name follows the chosen rig (PRJ-FR-27).
  const [typed, setTyped] = useState<string | null>(null)
  const offerRigId = dialog.kind === "split" ? dialog.group.rigId : rigId
  const taken = ctx.desired.groups.map((g) => g.name)
  const asked = dialog.kind === "rename" || !ctx.rigKnown(offerRigId) ? [] : candidateNames(dialog.kind, ctx.rigName(offerRigId), ctx.desired.groups.filter((g) => g.rigId === offerRigId).length)
  // The Library compares the names (PRJ-FR-27): the candidates, then the taken names.
  const keys = useQuery({ ...libraryQuery("projectGroupNameKeys", [...asked, ...taken]), enabled: asked.length > 0 })
  let offered: string
  if (dialog.kind === "rename") offered = dialog.group.name
  // Until the rig's name and the keys are read, offer nothing: a split then goes unnamed and the Library names it.
  else if (!keys.data) offered = ""
  else offered = firstFree(asked, keys.data.slice(0, asked.length), keys.data.slice(asked.length))
  const name = typed ?? offered
  const setName = setTyped
  const blank = name.trim() === ""
  const title = dialog.kind === "rename" ? m.common_rename_title({ name: dialog.group.name }) : dialog.kind === "split" ? m.project_label_split_group({ name: dialog.group.name }) : m.project_group_new()
  const label = dialog.kind === "rename" ? m.project_group_rename() : dialog.kind === "split" ? m.project_split_confirm() : m.project_label_create_group({ name: name.trim() || m.project_group_new() })
  const confirm: Action = {
    id: `${dialog.kind}-confirm`,
    label,
    kind: "primary",
    // A split may go unnamed: the library names it "<Rig> · 2".
    run: () => {
      if (dialog.kind === "rename") return ctx.writes.renameGroup(dialog.group.id, name.trim())
      if (dialog.kind === "split") return ctx.writes.splitGroup(dialog.group.id, dialog.sessions, blank ? null : name.trim())
      return ctx.writes.createGroup(rigId, name.trim(), dialog.sessions)
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={title} size="sm" confirm={confirm} blockers={blank && dialog.kind !== "split" ? [{ field: "name", label: m.project_name_required() }] : []}>
      {dialog.kind === "new-group" && rigsOfSelection.length > 1 ? <SelectField label={m.project_col_rig()} value={rigId} options={rigsOfSelection.map((id) => ({ value: id, label: ctx.rigName(id) }))} onChange={setRigId} /> : null}
      <TextField label={m.newproject_field_name()} field="name" value={name} onChange={setName} autoFocus description={dialog.kind === "split" ? m.project_split_moves({ count: dialog.sessions.length }) : undefined} />
    </FormDialog>
  )
}
