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
import { useEffect } from "react"
import { type ExpectedSession, library } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { ActionButton } from "@/components/app/actions"
import { useFollowLink } from "@/components/app/links"
import { SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { toast } from "@/components/app/feedback"
import { readError } from "./parts"
import { homeWrite, sessionQuery } from "./queries"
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
          <ActionButton action={{ id: "create-project", label: m.newproject_create(), opensDialog: true, run: () => { onOpenChange(false); follow({ to: "/projects", search: { new: "open" } }) } }} />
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
