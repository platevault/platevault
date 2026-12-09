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
import { X } from "lucide-react"
import { useState } from "react"
import { equipmentQuery } from "@/api/equipment"
import { failureOf, library, type TargetsSearchResult } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action } from "@/components/app/contracts"
import { ChoiceListField, TextAreaField, TextField } from "@/components/app/fields"
import { ActionError } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { TargetPicker, type TargetResultGroup, type TargetSource } from "@/components/app/pickers"
import { failureMessage } from "@/components/app/run-result"
import { NoSavedRigs } from "@/components/domain/saved-rigs"
import { projectWrite } from "./queries"

interface Subject {
  targetId: string
  name: string
}

function pickerSource(result: TargetsSearchResult): TargetSource {
  return result.source === "simbad" || result.source === "sesame" || result.source === "catalogue" ? result.source : "mine"
}

export function NewProjectDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  return open ? <NewProjectForm onClose={() => onOpenChange(false)} /> : null
}

function NewProjectForm({ onClose }: { onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const navigate = useNavigate()
  const [name, setName] = useState("")
  const [notes, setNotes] = useState("")
  const [query, setQuery] = useState("")
  const [subjects, setSubjects] = useState<Subject[]>([])
  const [rigIds, setRigIds] = useState<string[]>([])
  const rigs = useQuery(equipmentQuery())
  const rigsFailure = rigs.error ? failureOf(rigs.error) : null
  const [pickError, setPickError] = useState<string | null>(null)
  const text = query.trim()
  const search = useQuery({ ...libraryQuery("targetsSearch", text), enabled: text.length > 0 })
  const results = search.data?.results ?? []
  // Online results group under the provider that answered; the lookup's state shows once, on the first online group.
  const groups: TargetResultGroup[] = (["mine", "catalogue", "sesame", "simbad"] as const).map((source) => ({
    source,
    items: results
      .filter((r) => pickerSource(r) === source)
      .map((r) => ({ id: `${r.source}:${r.target.id}`, name: r.target.designation, detail: r.target.commonName ?? undefined, added: subjects.some((s) => s.targetId === r.target.id) })),
    status: source === "sesame" && search.isFetching ? "loading" : source === "sesame" && search.data?.simbad.state === "not_searched" ? "off" : undefined,
  }))
  const pick = async (optionId: string) => {
    const result = results.find((r) => `${r.source}:${r.target.id}` === optionId)
    if (!result) return
    setPickError(null)
    // A Project's subject is a saved Target: save a catalogue or online result first.
    if (result.source === "my_targets" || result.source === "library") {
      setSubjects((was) => [...was, { targetId: result.target.id, name: result.target.designation }])
      return
    }
    const acted = await library.targetsSearchResultAction(result)
    if (!acted.ok) {
      setPickError(failureMessage(m, acted.failure))
      return
    }
    const target = acted.data.target.candidate
    setSubjects((was) => (was.some((s) => s.targetId === target.id) ? was : [...was, { targetId: target.id, name: target.designation }]))
  }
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
      <TargetPicker
        label={m.project_subjects()}
        query={query}
        onQueryChange={setQuery}
        groups={groups}
        onPick={(option) => void pick(option.id)}
        error={pickError ?? undefined}
        description={m.newproject_subjects_hint()}
      />
      {subjects.length > 0 ? (
        <BoxTable
          label={m.project_subjects()}
          rows={subjects}
          columns={[{ id: "subject", header: m.project_col_subject(), cell: (s) => s.name, sortValue: (s) => s.name, rowHeader: true, truncate: true }]}
          getRowId={(s) => s.targetId}
          rowLabel={(s) => s.name}
          rowActions={(s) => [{ id: "remove", label: m.project_remove_named({ name: s.name }), icon: X, run: () => setSubjects((was) => was.filter((x) => x.targetId !== s.targetId)) }]}
        />
      ) : null}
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
