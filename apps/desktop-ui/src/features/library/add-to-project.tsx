/**
 * Add to Project for one session (PRJ-FR-19, LIB-FR-17): the user picks an
 * open Project, the library says what the addition adds (the session's
 * Target as a subject, its rig when the Project lacks it), and Add commits
 * exactly that addition at the revisions it was computed on. A stale
 * Project or session is refused as `conflict`; the dialog stays open with
 * the choice, and the preview reads again.
 *
 * The dialog names the Target it will add. Add sends the session revisions
 * and Target the caller rendered, never ones read when the dialog opened: a
 * preview on another Target or revision blocks Add and refreshes the
 * library reads, so the user confirms the newly named Target. A change after
 * that is refused by the write (`StalePrefill`, `conflict`).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ComponentType, useEffect, useRef, useState } from "react"
import { type ExpectedSession, type LibraryFailure, library } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { ActionButton } from "@/components/app/actions"
import { useFollowLink } from "@/components/app/links"
import { useDialogForm } from "@/components/app/form-dialog"
import { ActionError, toast } from "@/components/app/feedback"
import { failureMessage, readFailureText } from "@/components/app/run-result"
import { addState, type SelectionRead } from "@/components/domain/add-selection"
import { AddToProjectShell, additionItems, openProjects, openProjectsQuery, projectOptions } from "@/components/domain/add-to-project-dialog"
import { createProjectLink } from "./create-project"
import { admissionQuery, homeWrite, sessionQuery } from "./queries"
import { confirmedTarget } from "./session-intake"

const sameSession = (a: ExpectedSession, b: ExpectedSession) =>
  a.sessionId === b.sessionId && a.groupingRevision === b.groupingRevision && a.decisionRevision === b.decisionRevision

export function AddToProjectDialog({
  session,
  target,
  sessionName,
  open,
  onOpenChange,
}: {
  /** The session as the caller rendered it: the write commits only on it. */
  session: ExpectedSession
  /** The Target the caller showed; null where it showed none, and the dialog names the preview's. */
  target: { id: string; designation: string } | null
  sessionName: string
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const m = useMessages()
  const follow = useFollowLink()
  const client = useQueryClient()
  const projects = useQuery({ ...openProjectsQuery(), enabled: open })
  const openList = openProjects(projects.data)
  const { values, set } = useDialogForm(open, () => ({ projectId: "" }))
  const projectId = values.projectId || openList[0]?.id || ""
  const preview = useQuery({ ...libraryQuery("projectPreviewSessionAddition", session.sessionId, projectId), enabled: open && projectId !== "" })
  // Without a shown Target, the session's own read names the one the preview resolved.
  const read = useQuery({ ...sessionQuery(session.sessionId), enabled: open && target === null })
  const addition = preview.data
  const named = target ?? (read.data ? confirmedTarget(read.data) : null)
  // A preview on another Target or revision: the session changed since the caller read it.
  const changed = addition !== undefined && (!sameSession(addition.session, session) || (named !== null && named.id !== addition.targetId))
  useEffect(() => {
    if (changed) void client.invalidateQueries({ queryKey: ["library"] })
  }, [changed, client])
  const project = openList.find((p) => p.id === projectId)
  const label = m.session_add_session()
  // No open Project to add to: say so and offer to create the first one.
  const noOpenProject = projects.isSuccess && openList.length === 0
  // Create Project there opens New Project with this session's Target and confirmed rig.
  const admission = useQuery({ ...admissionQuery(session.sessionId), enabled: open && noOpenProject })
  // Create Project needs both reads: the latest read failing, even over cached data, keeps it unavailable; a successful read without a Target or rig still opens the sheet.
  const createReadError = admission.error ?? (target === null ? read.error : null)
  const retryCreateReads = () => void Promise.all([admission.refetch(), ...(target === null ? [read.refetch()] : [])])
  const ready = addition !== undefined && named !== null && !changed
  const reason = noOpenProject ? m.target_no_open_project() : preview.error ? readFailureText(m, preview.error) : read.error ? readFailureText(m, read.error) : changed ? m.session_target_changed() : m.home_reading()
  const unavailable = !ready ? { action: m.actions_blocked({ action: label }), reason, blockers: [] } : undefined
  return (
    <AddToProjectShell
      open={open}
      onOpenChange={onOpenChange}
      project={noOpenProject ? undefined : { value: projectId, options: projectOptions(openList), onChange: (next) => set({ projectId: next }) }}
      confirm={{
        id: "add-session",
        label,
        kind: "primary",
        unavailable,
        run: async () => {
          if (!ready || !addition || !named || !project) return
          const result = await homeWrite(client, () => library.projectAddSession(session, addition.projectId, addition.projectRevision, named.id, addition.addsSubject))
          if (result.ok) toast({ message: m.session_added_to_project({ session: sessionName, project: project.name }) })
          return result
        },
      }}
    >
      {noOpenProject ? (
        <>
          <p>{m.target_no_open_project()}</p>
          {createReadError ? <ActionError message={readFailureText(m, createReadError)} onRetry={retryCreateReads} /> : null}
          <ActionButton action={{ id: "create-project", label: m.newproject_create(), opensDialog: true, unavailable: createReadError ? { action: m.actions_blocked({ action: m.newproject_create() }), reason: readFailureText(m, createReadError), blockers: [] } : admission.isPending || (read.isLoading && target === null) ? { action: m.actions_blocked({ action: m.newproject_create() }), reason: m.home_reading(), blockers: [] } : undefined, run: () => { onOpenChange(false); follow(createProjectLink(named, admission.data?.intake.rigId)) } }} />
        </>
      ) : null}
      <KeyValueList items={[{ label: m.sessions_column_target(), value: named ? named.designation : "–" }, ...additionItems(m, addition ? [addition] : [])]} />
    </AddToProjectShell>
  )
}

/** The New Project sheet, passed in by the route: features do not import each other (I6). */
export type NewProjectSheet = ComponentType<{ open: boolean; onOpenChange: (open: boolean) => void; onCreated: (id: string, revision: number, name: string) => void }>

const NEW_PROJECT = "\u0000new"
const PROJECT_GONE: LibraryFailure = {
  source: "library",
  command: "projectAddSessions",
  error: { code: "not_found", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] },
}

/** A selected session with the Target and decision revision the Sessions page read for it; null where it read none. */
type AddedSession = { sessionId: string; expected: null; decisionRevision: number; targetId: string }
/** `available`: false where the session's latest read is not available (offline, missing), null while it is read. */
export type SessionTarget = { sessionId: string; targetId: string | null; decisionRevision: number | null; available?: boolean | null; name?: string }

/** The names of the sessions left out, the first three and a count of the rest, for the dialog and the toast. */
const leftOutNames = (left: readonly SessionTarget[]) => {
  const names = left.map((s) => s.name ?? s.sessionId)
  return names.length > 3 ? `${names.slice(0, 3).join(", ")} +${names.length - 3}` : names.join(", ")
}

/** A session's latest read for the shared selection model: its Project revision comes from the Projects list, so it is one. */
const sessionRead = (s: SessionTarget | undefined): SelectionRead =>
  s === undefined || s.available === false || (s.targetId === null && s.available !== null)
    ? { available: false, revision: 0 }
    : s.available === null || s.decisionRevision === null || s.targetId === null
      ? "reading"
      : { available: true, revision: 0 }

/** A session read successfully that has no Target: it cannot be added until it has one. */
const lacksTarget = (s: SessionTarget) => s.available !== false && s.available !== null && s.targetId === null

/** The state of the chosen `ids` on `sessions`, the latest the Sessions page read, with `destination` present or not. */
const selectionOf = (ids: readonly string[], sessions: readonly SessionTarget[], destination: boolean) =>
  addState({ chosen: ids.map((id) => ({ id, label: id })), phase: "selecting", armed: false, spent: null, rereads: 0 }, { destination, readOf: (id) => sessionRead(sessions.find((s) => s.sessionId === id)) })

/** The latest reads still stand on what Add was confirmed on: every session available, on the same Target and decision. */
const stillConfirmed = (committed: readonly AddedSession[], sessions: readonly SessionTarget[]) =>
  selectionOf(
    committed.map((c) => c.sessionId),
    sessions,
    true,
  ).state === "ready" && committed.every((c) => sessions.some((s) => s.sessionId === c.sessionId && s.targetId === c.targetId && s.decisionRevision === c.decisionRevision))

/**
 * Add to Project for the selected sessions (VSEL-AC-16): the user picks an
 * open Project or New Project…; the sessions are added only once that
 * Project exists, in one `project_add_sessions` call at its revision, each
 * session on the Target the Sessions page read for it. A session read
 * without a Target is left out and named in the dialog and the result toast;
 * a session not available or still unread blocks Add, as does having no
 * session with a Target. When the
 * created Project exists but the latest reads no longer stand on what Add was
 * confirmed on, nothing is sent: the choice returns with that Project
 * selected. Cancelling at either step adds nothing.
 */
export function AddSessionsToProjectDialog({ sessions: selected, unread, newProject: NewProject, onClose }: { sessions: SessionTarget[]; unread?: string; newProject: NewProjectSheet; onClose: () => void }) {
  const m = useMessages()
  // A session whose read succeeded with no Target is left out and named; the others are added (F-28).
  const sessions = selected.filter((s) => !lacksTarget(s))
  const leftOutSessions = selected.filter(lacksTarget)
  const leftOut = leftOutSessions.length
  const names = leftOutNames(leftOutSessions)
  const client = useQueryClient()
  const projects = useQuery(openProjectsQuery())
  const openList = openProjects(projects.data)
  const { values, set } = useDialogForm(true, () => ({ projectId: "", projectName: "" }))
  const [creating, setCreating] = useState(false)
  // Confirming New Project… closes this dialog as a step, not as a cancel: the sheet takes over.
  const handingOver = useRef(false)
  const projectId = values.projectId || openList[0]?.id || NEW_PROJECT
  const isNew = projectId === NEW_PROJECT
  // The sessions and Targets Add was confirmed on: New Project… hands over to a sheet, and the write sends exactly these once the latest reads still stand on them.
  const committed = useRef<AddedSession[]>([])
  // The latest reads the Sessions page passed: the handoff's Create returns after renders this closure never saw.
  const latest = useRef(sessions)
  latest.current = sessions
  // The sessions left out when Add was confirmed (count and names), for the result toast.
  const leftOutAt = useRef({ count: 0, names: "" })
  const leftOutNow = useRef({ count: leftOut, names })
  leftOutNow.current = { count: leftOut, names }
  const unreadNow = useRef(unread)
  unreadNow.current = unread
  // The destination is checked when Add runs: a Project that left the list is refused there, so the dialog stays open with the error.
  const selection = selectionOf(
    sessions.map((s) => s.sessionId),
    sessions,
    true,
  )
  const commit = () => {
    // Checked again on the latest reads: submit starts only from Ready.
    const now = latest.current
    if (unreadNow.current !== undefined || selectionOf(now.map((s) => s.sessionId), now, true).state !== "ready") return false
    leftOutAt.current = leftOutNow.current
    committed.current = now.map((s) => ({ sessionId: s.sessionId, expected: null, decisionRevision: s.decisionRevision!, targetId: s.targetId! }))
    return true
  }
  const addTo = async (id: string, revision: number, name: string, added: AddedSession[]) => {
    const result = await homeWrite(client, () => library.projectAddSessions(id, revision, added, null))
    if (result.ok) {
      const { count: skipped, names: left } = leftOutAt.current
      toast({ message: skipped > 0 ? m.sessions_added_some_to_project({ count: added.length, project: name, skipped, names: left }) : m.sessions_added_to_project({ count: added.length, project: name }) })
    }
    return result
  }
  const label = isNew ? m.newproject_title() : m.sessions_add_count({ count: sessions.length })
  const project = openList.find((p) => p.id === projectId)
  // The chosen Project left the list (it closed). It stays shown but cannot be added to, so the choice is made again.
  const gone = !isNew && !project && values.projectId !== "" ? [{ value: values.projectId, label: values.projectName, disabled: true }] : []
  // The Project New Project… created, until the latest reads settle: Create refreshes them, so the add waits for that refresh rather than judging a read in flight.
  const [created, setCreated] = useState<{ id: string; revision: number; name: string } | null>(null)
  const settling = selectionOf(committed.current.map((c) => c.sessionId), sessions, true).state === "rereading"
  useEffect(() => {
    if (!created || settling) return
    setCreated(null)
    const { id, revision, name } = created
    const back = () => {
      handingOver.current = false
      set({ projectId: id, projectName: name })
      setCreating(false)
    }
    // The Project exists, but a chosen session changed, failed to read or is unavailable now: send nothing, back to the choice with the Project selected.
    if (unread !== undefined || !stillConfirmed(committed.current, sessions)) {
      void client.invalidateQueries({ queryKey: ["library"] })
      return back()
    }
    void addTo(id, revision, name, committed.current).then((result) => {
      // Both writes succeeded: the handoff and the sheet close, nothing to discard.
      if (result.ok) return onClose()
      // The Project exists: back to the choice with it selected and the reads refreshed, so Add retries on what is shown now.
      toast({ message: failureMessage(m, result.failure) })
      back()
    })
  })
  // Why Add does nothing: shown in the dialog in words, not only in the blockers preview that needs a hover.
  const blocked = (reason: string) => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  const unavailable =
    unread !== undefined
      ? blocked(unread)
      : sessions.length === 0
        ? blocked(m.sessions_add_needs_target({ count: leftOut, names }))
      : selection.state === "blocked" && selection.reason === "unavailable"
        ? blocked(sessions.some((s) => s.available === false) ? m.target_no_available_session() : m.session_no_target())
        : selection.state !== "ready"
          ? blocked(m.home_reading())
          : projects.isError
            ? blocked(m.projects_read_failed())
            : projects.isPending
              ? blocked(m.home_reading())
              : undefined
  // Added sessions are named by the Add button; the ones left out are said in words beside it.
  const why = unavailable ? unavailable.reason : leftOut > 0 ? m.sessions_add_left_out({ count: leftOut, names }) : null
  if (creating)
    return <NewProject open onOpenChange={(open) => !open && onClose()} onCreated={(id, revision, name) => setCreated({ id, revision, name })} />
  return (
    <AddToProjectShell
      open
      onOpenChange={(open) => !open && !handingOver.current && onClose()}
      project={{
        value: projectId,
        options: [...projectOptions(openList), ...gone, { value: NEW_PROJECT, label: m.newproject_title() }],
        onChange: (next) => set({ projectId: next, projectName: openList.find((p) => p.id === next)?.name ?? "" }),
      }}
      confirm={{
        id: "add-sessions",
        label,
        kind: "primary",
        opensDialog: isNew,
        unavailable,
        run: async () => {
          if (!commit()) return
          if (isNew) {
            handingOver.current = true
            setCreating(true)
            return { ok: true as const, data: undefined }
          }
          // The chosen Project left the list (it closed): refuse, so the dialog stays open and the user chooses again.
          return project ? addTo(project.id, project.revision, project.name, committed.current) : { ok: false as const, failure: PROJECT_GONE }
        },
      }}
    >
      {/* Always mounted so a screen reader announces the reason when it appears. */}
      <p role="status" data-testid="add-blocked-reason">
        {why ? (unavailable ? `${m.actions_blocked({ action: label })} · ${why}` : why) : null}
      </p>
    </AddToProjectShell>
  )
}
