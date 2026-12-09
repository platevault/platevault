/**
 * Add to Project from a Target page (J20 S1, PRJ-FR-19): the user picks an
 * open Project and one of this Target's sessions, the library says what the
 * addition adds (`project_preview_session_addition`), and Add commits
 * exactly that addition at the revisions the preview read
 * (`project_add_session`). A stale Project or session is refused as
 * `conflict`: every library read refreshes, the dialog stays open with the
 * choice, and the preview reads again.
 *
 * Features never import each other (I6), so this is the Targets area's own
 * dialog over the same commands Library's session Add to Project uses.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ActionResult, library, type ProjectSummary } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { toast } from "@/components/app/feedback"
import { readFailure } from "./parts"

/** Every Project by name, Closed ones left out by the library: what Add to Project offers once Open. */
export const openProjectsQuery = () => libraryQuery("projectList", null, false, 0, 1000)

/** The Projects Add to Project can add to. */
export const openProjects = (projects: readonly ProjectSummary[] | null | undefined) => (projects ?? []).filter((p) => p.lifecycle === "open")

/** Run the addition and, on success or `conflict`, refresh every library read: the Target's row, Projects and the preview. */
async function projectWrite<T>(client: ReturnType<typeof useQueryClient>, write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
  const result = await write()
  const conflict = !result.ok && result.failure.source === "library" && result.failure.error.code === "conflict"
  if (result.ok || conflict) await client.invalidateQueries({ queryKey: ["library"] })
  return result
}

export function AddToProjectDialog({
  projects,
  sessions,
  open,
  onOpenChange,
}: {
  projects: readonly ProjectSummary[]
  sessions: readonly { value: string; label: string }[]
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm(open, () => ({ projectId: "", sessionId: "" }))
  const projectId = values.projectId || projects[0]?.id || ""
  const sessionId = values.sessionId || sessions[0]?.value || ""
  const preview = useQuery({ ...libraryQuery("projectPreviewSessionAddition", sessionId, projectId), enabled: open && projectId !== "" && sessionId !== "" })
  const addition = preview.data
  const project = projects.find((p) => p.id === projectId)
  const session = sessions.find((s) => s.value === sessionId)
  const label = m.session_add_session()
  const unavailable = !addition
    ? { action: m.actions_blocked({ action: label }), reason: preview.error ? readFailure(m, preview.error) : sessions.length === 0 ? m.target_no_sessions() : m.home_reading(), blockers: [] }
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
          const result = await projectWrite(client, () => library.projectAddSession(addition.session, addition.projectId, addition.projectRevision))
          if (result.ok) toast({ message: m.session_added_to_project({ session: session?.label ?? "", project: project.name }) })
          return result
        },
      }}
    >
      <SelectField label={m.nav_projects()} value={projectId} options={projects.map((p) => ({ value: p.id, label: p.name }))} onChange={(next) => set({ projectId: next })} />
      <SelectField label={m.nav_sessions()} value={sessionId} options={[...sessions]} onChange={(next) => set({ sessionId: next })} />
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
