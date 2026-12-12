/**
 * Add to Project for one session (PRJ-FR-19, LIB-FR-17): the user picks an
 * open Project, the library says what the addition adds (the session's
 * Target as a subject, its rig when the Project lacks it), and Add commits
 * exactly that addition at the revisions it was computed on. A stale
 * Project or session is refused as `conflict`; the dialog stays open with
 * the choice, and the preview reads again.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ComponentType, useRef, useState } from "react"
import { type ExpectedSession, type LibraryFailure, library } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { toast } from "@/components/app/feedback"
import { failureMessage } from "@/components/app/run-result"
import { homeWrite } from "./queries"
import { readError } from "./parts"

/** Open Projects by name: what Add to Project offers. */
export const openProjectsQuery = () => libraryQuery("projectList", null, false, 0, 1000)

export function AddToProjectDialog({ session, sessionName, open, onOpenChange }: { session: ExpectedSession; sessionName: string; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const projects = useQuery({ ...openProjectsQuery(), enabled: open })
  const openProjects = (projects.data ?? []).filter((p) => p.lifecycle === "open")
  const { values, set } = useDialogForm(open, () => ({ projectId: "" }))
  const projectId = values.projectId || openProjects[0]?.id || ""
  const preview = useQuery({ ...libraryQuery("projectPreviewSessionAddition", session.sessionId, projectId), enabled: open && projectId !== "" })
  const addition = preview.data
  const project = openProjects.find((p) => p.id === projectId)
  const label = m.session_add_session()
  const unavailable = !addition
    ? { action: m.actions_blocked({ action: label }), reason: preview.error ? readError(m, preview.error) : m.home_reading(), blockers: [] }
    : undefined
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
          if (!addition || !project) return
          const result = await homeWrite(client, () => library.projectAddSession(addition.session, addition.projectId, addition.projectRevision))
          if (result.ok) toast({ message: m.session_added_to_project({ session: sessionName, project: project.name }) })
          return result
        },
      }}
    >
      <SelectField label={m.nav_projects()} value={projectId} options={openProjects.map((p) => ({ value: p.id, label: p.name }))} onChange={(next) => set({ projectId: next })} />
      {addition ? (
        <KeyValueList
          items={[
            ...(addition.addsSubject ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : []),
            ...(addition.addedRig ? [{ label: m.home_adds(), value: m.session_adds_rig({ name: addition.addedRig.name }) }] : []),
          ]}
        />
      ) : null}
    </FormDialog>
  )
}

/** The New Project sheet, passed in by the route: features do not import each other (I6). */
export type NewProjectSheet = ComponentType<{ open: boolean; onOpenChange: (open: boolean) => void; onCreated: (id: string, revision: number, name: string) => void }>

const NEW_PROJECT = "\u0000new"
const PROJECT_GONE: LibraryFailure = {
  source: "library",
  command: "projectAddSessions",
  error: { code: "not_found", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null },
}

/**
 * Add to Project for the selected sessions (VSEL-AC-16): the user picks an
 * open Project or New Project…; the sessions are added only once that
 * Project exists, in one `project_add_sessions` call at its revision.
 * Cancelling at either step adds nothing.
 */
export function AddSessionsToProjectDialog({ sessionIds, newProject: NewProject, onClose }: { sessionIds: string[]; newProject: NewProjectSheet; onClose: () => void }) {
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
  const addTo = async (id: string, revision: number, name: string) => {
    const result = await homeWrite(client, () => library.projectAddSessions(id, revision, sessionIds.map((sessionId) => ({ sessionId, expected: null })), null))
    if (result.ok) toast({ message: m.sessions_added_to_project({ count: sessionIds.length, project: name }) })
    return result
  }
  const label = isNew ? m.newproject_title() : m.sessions_add_count({ count: sessionIds.length })
  const project = openProjects.find((p) => p.id === projectId)
  // The chosen Project left the list (it closed). It stays shown but cannot be added to, so the choice is made again.
  const gone = !isNew && !project && values.projectId !== "" ? [{ value: values.projectId, label: values.projectName, disabled: true }] : []
  if (creating)
    return (
      <NewProject
        open
        onOpenChange={(open) => !open && onClose()}
        onCreated={(id, revision, name) => {
          void addTo(id, revision, name).then((result) => {
            if (!result.ok) toast({ message: failureMessage(m, result.failure) })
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
        unavailable: projects.isError
          ? { action: m.actions_blocked({ action: label }), reason: readError(m, projects.error), blockers: [] }
          : projects.isPending
            ? { action: m.actions_blocked({ action: label }), reason: m.home_reading(), blockers: [] }
            : undefined,
        run: async () => {
          if (isNew) {
            handingOver.current = true
            setCreating(true)
            return { ok: true as const, data: undefined }
          }
          // The chosen Project left the list (it closed): refuse, so the dialog stays open and the user chooses again.
          return project ? addTo(project.id, project.revision, project.name) : { ok: false as const, failure: PROJECT_GONE }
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
