/**
 * Edit… (065 PRJ-FR-01): the Project's name and notes, written against the
 * record's revision. It needs the full record, which the Project page reads
 * through `useProjectRecord`; the page keeps Edit… unavailable until it can.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useRef, useState } from "react"
import { library, type Project } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { TextAreaField, TextField } from "@/components/app/fields"
import { toast } from "@/components/app/feedback"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { failureMessage, isConflict } from "@/components/app/run-result"
import { type ProjectHeader, projectWrite, useProjectRecord } from "./queries"

/** The field a library `invalid_input` names when another Project holds the name. */
const NAME_PATH = { name: "name" }

export function ProjectDetailsDialog({ header, open, onOpenChange }: { header: ProjectHeader; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const record = useProjectRecord(header.id)
  const retried = useRef(false)
  if (!open) return null
  if (record.state === "ready") return <DetailsForm project={record.project} onClose={() => onOpenChange(false)} />
  if (record.state === "failed") {
    // The read failed: say so and offer Retry or Cancel, as the Project header does; Edit… again re-reads on mount.
    // A successful retry swaps this dialog for the form: FormDialog would read that success as "done" and close, so it is held open.
    const retry: Action = {
      id: "retry-record",
      label: m.verb_retry(),
      kind: "primary",
      run: async () => {
        if ((await record.retry()).data) {
          retried.current = true
          return
        }
        throw new Error("project_get failed again")
      },
    }
    return (
      <FormDialog open onOpenChange={(next) => !(next || retried.current) && onOpenChange(false)} title={m.project_edit()} size="md" confirm={retry}>
        <p role="alert">{m.project_record_failed()}</p>
      </FormDialog>
    )
  }
  return null
}

function DetailsForm({ project, onClose }: { project: Project; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // The edit is of the record the dialog opened on: a re-read underneath it never moves the revision it sends.
  const [{ id, revision }] = useState(project)
  const { values, set, shown, refusing } = useDialogForm<{ name: string }>(true, () => ({ name: project.name }))
  const name = values.name
  const [notes, setNotes] = useState(project.notes ?? "")
  const label = m.settings_save()
  const confirm: Action = {
    id: "save-project",
    label,
    kind: "primary",
    run: async () => {
      const result = await refusing(projectWrite(client, () => library.projectUpdate(id, revision, name.trim(), notes.trim() === "" ? null : notes)), NAME_PATH)
      // A stale edit is never sent again on the new revision: the dialog closes on the re-read and says why.
      if (isConflict(result)) {
        toast({ message: failureMessage(m, result.failure) })
        onClose()
      }
      return result
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_edit()} size="md" confirm={confirm} blockers={name.trim() === "" ? [{ field: "name", label: m.project_name_required() }] : []}>
      <TextField label={m.newproject_field_name()} field="name" value={name} onChange={(next) => set({ name: next })} error={shown({}, "name", m.project_error_name_taken({ name: name.trim() }))} autoFocus required />
      <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} />
    </FormDialog>
  )
}
