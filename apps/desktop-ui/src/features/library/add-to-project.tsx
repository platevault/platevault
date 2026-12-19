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
import { SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { ActionError, toast } from "@/components/app/feedback"
import { failureMessage } from "@/components/app/run-result"
import { addSelection } from "@/components/domain/add-selection"
import { readError } from "./parts"
import { createProjectLink } from "./create-project"
import { admissionQuery, homeWrite, sessionQuery } from "./queries"
import { confirmedTarget } from "./session-intake"

/** Open Projects by name: what Add to Project offers. */
export const openProjectsQuery = () => libraryQuery("projectList", null, false, 0, 1000)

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
  const openProjects = (projects.data ?? []).filter((p) => p.lifecycle === "open")
  const { values, set } = useDialogForm(open, () => ({ projectId: "" }))
  const projectId = values.projectId || openProjects[0]?.id || ""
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
  const project = openProjects.find((p) => p.id === projectId)
  const label = m.session_add_session()
  // No open Project to add to: say so and offer to create the first one.
  const noOpenProject = projects.isSuccess && openProjects.length === 0
  // Create Project there opens New Project with this session's Target and confirmed rig.
  const admission = useQuery({ ...admissionQuery(session.sessionId), enabled: open && noOpenProject })
  // Create Project needs both reads: the latest read failing, even over cached data, keeps it unavailable; a successful read without a Target or rig still opens the sheet.
  const createReadError = admission.error ?? (target === null ? read.error : null)
  const retryCreateReads = () => void Promise.all([admission.refetch(), ...(target === null ? [read.refetch()] : [])])
  const ready = addition !== undefined && named !== null && !changed
  const reason = noOpenProject ? m.target_no_open_project() : preview.error ? readError(m, preview.error) : read.error ? readError(m, read.error) : changed ? m.session_target_changed() : m.home_reading()
  const unavailable = !ready ? { action: m.actions_blocked({ action: label }), reason, blockers: [] } : undefined
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.session_add_to_project()}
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
          {createReadError ? <ActionError message={readError(m, createReadError)} onRetry={retryCreateReads} /> : null}
          <ActionButton action={{ id: "create-project", label: m.newproject_create(), opensDialog: true, unavailable: createReadError ? { action: m.actions_blocked({ action: m.newproject_create() }), reason: readError(m, createReadError), blockers: [] } : admission.isPending || (read.isLoading && target === null) ? { action: m.actions_blocked({ action: m.newproject_create() }), reason: m.home_reading(), blockers: [] } : undefined, run: () => { onOpenChange(false); follow(createProjectLink(named, admission.data?.intake.rigId)) } }} />
        </>
      ) : (
        <SelectField label={m.nav_projects()} value={projectId} options={openProjects.map((p) => ({ value: p.id, label: p.name }))} onChange={(next) => set({ projectId: next })} />
      )}
      <KeyValueList
        items={[
          { label: m.sessions_column_target(), value: named ? named.designation : "–" },
          ...(addition?.addsSubject ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : []),
          ...(addition?.addedRig ? [{ label: m.home_adds(), value: m.session_adds_rig({ name: addition.addedRig.name }) }] : []),
        ]}
      />
    </FormDialog>
  )
}

/** The New Project sheet, passed in by the route: features do not import each other (I6). */
export type NewProjectSheet = ComponentType<{ open: boolean; onOpenChange: (open: boolean) => void; onCreated: (id: string, revision: number, name: string) => void }>

const NEW_PROJECT = "\u0000new"
const PROJECT_GONE: LibraryFailure = {
  source: "library",
  command: "projectAddSessions",
  error: { code: "not_found", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] },
}

/** A selected session with the Target and decision revision the Sessions page read for it; null where it read none. */
type AddedSession = { sessionId: string; expected: null; decisionRevision: number; targetId: string }
export type SessionTarget = { sessionId: string; targetId: string | null; decisionRevision: number | null }

/**
 * Add to Project for the selected sessions (VSEL-AC-16): the user picks an
 * open Project or New Project…; the sessions are added only once that
 * Project exists, in one `project_add_sessions` call at its revision, each
 * session on the Target the Sessions page read for it (a session without one
 * cannot be added, so Add stays unavailable). Cancelling at either step adds
 * nothing.
 */
export function AddSessionsToProjectDialog({ sessions, unread, newProject: NewProject, onClose }: { sessions: SessionTarget[]; unread?: string; newProject: NewProjectSheet; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const projects = useQuery(openProjectsQuery())
  const openProjects = (projects.data ?? []).filter((p) => p.lifecycle === "open")
  const { values, set } = useDialogForm(true, () => ({ projectId: "", projectName: "" }))
  const [creating, setCreating] = useState(false)
  // Confirming New Project… closes this dialog as a step, not as a cancel: the sheet takes over.
  const handingOver = useRef(false)
  const projectId = values.projectId || openProjects[0]?.id || NEW_PROJECT
  const isNew = projectId === NEW_PROJECT
  // The sessions and Targets Add was confirmed on: New Project… hands over to a sheet, and reads that refresh meanwhile must not drop a session from the write.
  const committed = useRef<AddedSession[]>([])
  // The shared selection model: the chosen sessions are the ones the Sessions page passed, each available once it has a Target. The Project revision comes from one read here (the Projects list), so the reads never mix revisions.
  const selection = addSelection(
    sessions.map((s) => s.sessionId),
    (id) => {
      const s = sessions.find((x) => x.sessionId === id)!
      return s.targetId === null ? { available: false, revision: 0 } : s.decisionRevision === null ? undefined : { available: true, revision: 0 }
    },
  )
  const commit = () => {
    if (selection.state !== "ready") return false
    committed.current = sessions.map((s) => ({ sessionId: s.sessionId, expected: null, decisionRevision: s.decisionRevision!, targetId: s.targetId! }))
    return true
  }
  const addTo = async (id: string, revision: number, name: string, added: AddedSession[]) => {
    const result = await homeWrite(client, () => library.projectAddSessions(id, revision, added, null))
    if (result.ok) toast({ message: m.sessions_added_to_project({ count: added.length, project: name }) })
    return result
  }
  const label = isNew ? m.newproject_title() : m.sessions_add_count({ count: sessions.length })
  const project = openProjects.find((p) => p.id === projectId)
  // The chosen Project left the list (it closed). It stays shown but cannot be added to, so the choice is made again.
  const gone = !isNew && !project && values.projectId !== "" ? [{ value: values.projectId, label: values.projectName, disabled: true }] : []
  if (creating)
    return (
      <NewProject
        open
        onOpenChange={(open) => !open && onClose()}
        onCreated={(id, revision, name) => {
          void addTo(id, revision, name, committed.current).then((result) => {
            // Both writes succeeded: the handoff and the sheet close, nothing to discard.
            if (result.ok) return onClose()
            // The Project exists: back to the choice with it selected and the reads refreshed, so Add retries on what is shown now.
            toast({ message: failureMessage(m, result.failure) })
            handingOver.current = false
            set({ projectId: id, projectName: name })
            setCreating(false)
          })
        }}
      />
    )
  return (
    <FormDialog
      open
      onOpenChange={(open) => !open && !handingOver.current && onClose()}
      title={m.session_add_to_project()}
      confirm={{
        id: "add-sessions",
        label,
        kind: "primary",
        opensDialog: isNew,
        unavailable: unread !== undefined
          ? { action: m.actions_blocked({ action: label }), reason: unread, blockers: [] }
          : selection.state === "unavailable"
            ? { action: m.actions_blocked({ action: label }), reason: m.session_no_target(), blockers: [] }
            : selection.state !== "ready"
              ? { action: m.actions_blocked({ action: label }), reason: m.home_reading(), blockers: [] }
              : projects.isError
                ? { action: m.actions_blocked({ action: label }), reason: m.projects_read_failed(), blockers: [] }
                : projects.isPending
                  ? { action: m.actions_blocked({ action: label }), reason: m.home_reading(), blockers: [] }
                  : undefined,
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
      <SelectField
        label={m.nav_projects()}
        value={projectId}
        options={[...openProjects.map((p) => ({ value: p.id, label: p.name })), ...gone, { value: NEW_PROJECT, label: m.newproject_title() }]}
        onChange={(next) => set({ projectId: next, projectName: openProjects.find((p) => p.id === next)?.name ?? "" })}
      />
    </FormDialog>
  )
}
