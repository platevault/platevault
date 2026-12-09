/**
 * New Project… (065 PRJ-FR-01/02): a name, notes, the subjects it
 * collects for, each a saved Target, and the rigs whose sessions it
 * suggests, any of the saved rigs; Create needs a name, a subject and a
 * rig. Picking a search result that is not
 * saved yet acts on it first (`targets_search_result_action`, which adds and
 * favourites it), so the Project names a Target the library holds. Goals
 * can't be set here yet: they wait for goal editing (astro-plan-wre19.3 and
 * the goal dialogs) and stay visibly unavailable.
 * Create Project opens the new Project.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { useState } from "react"
import { equipmentQuery } from "@/api/equipment"
import { failureOf, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { ChoiceListField, TextAreaField, TextField } from "@/components/app/fields"
import { ActionError } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { NoSavedRigs } from "@/components/domain/saved-rigs"
import { projectWrite } from "./queries"
import { type Subject, SubjectsField } from "./subjects-field"

export function NewProjectDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  return open ? <NewProjectForm onClose={() => onOpenChange(false)} /> : null
}

function NewProjectForm({ onClose }: { onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const navigate = useNavigate()
  const [name, setName] = useState("")
  const [notes, setNotes] = useState("")
  const [subjects, setSubjects] = useState<Subject[]>([])
  const [rigIds, setRigIds] = useState<string[]>([])
  const rigs = useQuery(equipmentQuery())
  const rigsFailure = rigs.error ? failureOf(rigs.error) : null
  const label = m.newproject_create()
  // The library refuses a Project without a subject or a rig (project_create), so Create says so first.
  const missing = name.trim() === "" ? m.project_name_required() : subjects.length === 0 ? m.project_subject_required() : rigIds.length === 0 ? m.project_rig_required() : null
  const create: Action = {
    id: "create-project",
    label,
    kind: "primary",
    unavailable: missing ? { action: m.actions_blocked({ action: label }), reason: missing, blockers: [] } : undefined,
    run: async () => {
      const result = await projectWrite(client, () =>
        library.projectCreate(
          name.trim(),
          notes.trim() === "" ? null : notes.trim(),
          subjects.map((s) => ({ targetId: s.targetId })),
          rigIds,
          [],
        ),
      )
      if (result.ok) void navigate({ to: "/projects/$projectId", params: { projectId: result.data.id } })
      return result
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.newproject_title()} size="md" confirm={create}>
      <TextField label={m.newproject_field_name()} value={name} onChange={setName} placeholder={m.newproject_name_placeholder()} autoFocus required />
      <SubjectsField subjects={subjects} onChange={setSubjects} />
      {rigs.error ? (
        <ActionError message={rigsFailure ? failureMessage(m, rigsFailure) : m.action_failure_unreachable()} onRetry={() => void rigs.refetch()} />
      ) : (
        <ChoiceListField
          label={m.project_rigs()}
          value={rigIds}
          options={(rigs.data ?? []).map((rig) => ({ value: rig.id, label: rig.name }))}
          onChange={setRigIds}
          empty={rigs.isPending ? m.common_loading() : <NoSavedRigs />}
        />
      )}
      {/* Goals wait for goal editing (the Project record, astro-plan-wre19.3, and the goal dialogs): a goal set wrong here could not be fixed afterwards. */}
      <ActionButton action={{ id: "add-goal", label: m.goal_add(), unavailable: { action: m.actions_blocked({ action: m.goal_add() }), reason: m.project_edit_unavailable(), blockers: [] }, run: () => undefined }} />
      <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} />
    </FormDialog>
  )
}
