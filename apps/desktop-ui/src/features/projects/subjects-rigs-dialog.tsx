/**
 * Subjects and rigs… (065 PRJ-FR-02/09, J20 S4 and S9): replace the
 * Project's subjects (`project_set_subjects`) and rigs (`project_set_rigs`),
 * the criteria its suggestions follow. Neither write adds or removes a held
 * session or builds a View. A subject removed keeps its goals hidden; they
 * return when its Target is added back (D-W128).
 *
 * Each write names the revision it read and the next names the revision the
 * first returned, so Save never sends a stale one. A stale edit closes the
 * dialog on the re-read and says why, as Edit… does.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { equipmentQuery } from "@/api/equipment"
import { type ActionResult, failureOf, library, type Project } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { ChoiceListField } from "@/components/app/fields"
import { ActionError, toast } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { NoSavedRigs } from "@/components/domain/saved-rigs"
import { projectWrite } from "./queries"
import { type Subject, SubjectsField } from "./subjects-field"

const same = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((x, i) => x === b[i])

export function SubjectsRigsDialog({ project, onClose }: { project: Project; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // What the dialog opened on, moved on by each write it lands: a re-read underneath never changes the revision it sends.
  const [saved, setSaved] = useState(() => ({ revision: project.revision, subjectIds: project.subjects.map((s) => s.targetId), rigIds: project.rigIds }))
  const [subjects, setSubjects] = useState<Subject[]>(() => project.subjects.map((s) => ({ targetId: s.targetId, name: s.name ?? s.designation, label: s.name })))
  const [rigIds, setRigIds] = useState<string[]>(project.rigIds)
  const rigs = useQuery(equipmentQuery())
  const rigsFailure = rigs.error ? failureOf(rigs.error) : null
  const label = m.settings_save()
  const missing = subjects.length === 0 ? m.project_subject_required() : rigIds.length === 0 ? m.project_rig_required() : null
  const closeOnConflict = (result: ActionResult<Project>) => {
    if (!result.ok && result.failure.source === "library" && result.failure.error.code === "conflict") {
      toast({ message: failureMessage(m, result.failure) })
      onClose()
    }
    return result
  }
  const save: Action = {
    id: "save-subjects-rigs",
    label,
    kind: "primary",
    unavailable: missing ? { action: m.actions_blocked({ action: label }), reason: missing, blockers: [] } : undefined,
    run: async () => {
      let revision = saved.revision
      const subjectIds = subjects.map((s) => s.targetId)
      if (!same(subjectIds, saved.subjectIds)) {
        const result = closeOnConflict(await projectWrite(client, () => library.projectSetSubjects(project.id, revision, subjects.map((s) => ({ targetId: s.targetId, name: s.label ?? null })))))
        if (!result.ok) return result
        revision = result.data.revision
        setSaved((was) => ({ ...was, revision, subjectIds }))
      }
      if (!same(rigIds, saved.rigIds)) {
        const result = closeOnConflict(await projectWrite(client, () => library.projectSetRigs(project.id, revision, rigIds)))
        if (!result.ok) return result
        setSaved((was) => ({ ...was, revision: result.data.revision, rigIds }))
      }
      return { ok: true, data: null }
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_subjects_rigs_title()} size="md" confirm={save}>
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
    </FormDialog>
  )
}
