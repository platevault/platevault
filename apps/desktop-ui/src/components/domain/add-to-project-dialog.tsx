/**
 * What every Add to Project dialog shares (PRJ-FR-19): the open Projects it
 * offers, the dialog shell and its Project field, the preview-to-read mapping
 * for the selection model (`add-selection`), the Refresh previews blocker and
 * the list of what an addition adds. Library's and Targets' dialogs keep only
 * what differs, the session choices and the write; features never import
 * each other (I6), so the shared part lives here.
 */
import type { ReactNode } from "react"
import type { ProjectAddition, ProjectSummary } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import type { SelectionRead } from "@/components/domain/add-selection"
import type { Messages } from "@/lib/i18n"

/** Every Project by name, Closed ones left out by the library: what Add to Project offers once Open. */
export const openProjectsQuery = () => libraryQuery("projectList", null, false, 0, 1000)

/** The Projects Add to Project can add to. */
export const openProjects = (projects: readonly ProjectSummary[] | null | undefined) => (projects ?? []).filter((p) => p.lifecycle === "open")

/**
 * The dialog every Add to Project entry point opens: its title, one action, and
 * the Project to add to chosen from `project.options` (callers may add a New
 * Project… entry or a disabled one). `project` is left out where there is no
 * open Project to choose; `children` follow the field.
 */
export function AddToProjectShell({
  open,
  onOpenChange,
  confirm,
  project,
  children,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  confirm: Action
  project?: { value: string; options: { value: string; label: string; disabled?: boolean }[]; onChange: (next: string) => void }
  children?: ReactNode
}) {
  const m = useMessages()
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={m.session_add_to_project()} confirm={confirm}>
      {project ? <SelectField label={m.nav_projects()} value={project.value} options={project.options} onChange={project.onChange} /> : null}
      {children}
    </FormDialog>
  )
}

/** An open Project as a choice. */
export const projectOptions = (projects: readonly ProjectSummary[]) => projects.map((p) => ({ value: p.id, label: p.name }))

/** A session's addition preview as the selection model's read: available only when it is on `targetId`. */
export function previewRead(
  preview: { isFetching: boolean; error: unknown; data?: ProjectAddition },
  targetId: string,
): SelectionRead {
  // A failed re-read keeps its old data: never count it as read.
  if (preview.isFetching) return "reading"
  if (preview.error) return "failed"
  if (!preview.data) return "reading"
  return { available: preview.data.targetId === targetId, revision: preview.data.projectRevision }
}

/** What the additions add, each once: the Target as a subject, and each rig the Project lacks. */
export function additionItems(m: Messages, additions: readonly ProjectAddition[]) {
  const rigs = [...new Map(additions.flatMap((a) => (a.addedRig ? [[a.addedRig.id, a.addedRig.name] as const] : []))).values()]
  return [
    ...(additions.some((a) => a.addsSubject) ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : []),
    ...rigs.map((name) => ({ label: m.home_adds(), value: m.session_adds_rig({ name }) })),
  ]
}
