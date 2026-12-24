/**
 * New Project… (065 PRJ-FR-01/02): a name, notes, the subjects it
 * collects for, each a saved Target, and the rigs whose sessions it
 * suggests, any of the saved rigs; Create needs a name, a subject and a
 * rig. Picking a search result that is not
 * saved yet acts on it first (`targets_search_result_action`, which adds and
 * favourites it), so the Project names a Target the library holds. Goals are
 * set once for the sheet, by hand or copied from a template
 * (`goal_template_list`), and Create sets them for every subject, each goal
 * with its own quality bar (D-W90). A
 * failed template read says so with Retry; the draft stays as it is.
 * Create Project opens the new Project. A session's Create Project opens the
 * sheet with its confirmed Target as the subject and its confirmed rig chosen
 * (`initialSubjects`, `initialRigIds`); nothing is created until Create.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { useRef, useState } from "react"
import { equipmentQuery } from "@/api/equipment"
import { failureOf, library, type NativePathWire, type ViewMode } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useAddRig } from "@/app/add-rig"
import { useRoutable } from "@/app/navigation"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { ChoiceListField, TextAreaField, TextField } from "@/components/app/fields"
import { ConfirmDialog } from "@/components/app/confirm-dialog"
import { PlaceLink } from "@/components/app/previews"
import { ActionButton } from "@/components/app/actions"
import { ActionError, toast } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage, readFailureMessage } from "@/components/app/run-result"
import { type GoalDraft, goalKindsError, GoalValuesEditor, NO_GOALS } from "@/components/domain/goal-fields"
import { NoSavedRigs } from "@/components/domain/saved-rigs"
import { draftOf, goalInputsOf } from "./goal-draft"
import { LinkChipView, modeFor, useProjectFolder } from "./project-folder"
import { projectWrite } from "./queries"
import { pathText } from "./words"
import { type Subject, SubjectsField } from "./subjects-field"

/** `onCreated` replaces opening the new Project: the caller continues with the Project it just got, at its revision, and closes the sheet when it is done. */
export function NewProjectDialog({ open, onOpenChange, initialSubjects = [], initialRigIds = [], onCreated }: { open: boolean; onOpenChange: (open: boolean) => void; initialSubjects?: Subject[]; initialRigIds?: string[]; onCreated?: (id: string, revision: number, name: string) => void }) {
  return open ? <NewProjectForm initialSubjects={initialSubjects} initialRigIds={initialRigIds} onCreated={onCreated} onClose={() => onOpenChange(false)} /> : null
}

// Settings › Equipment, for a shell that supplies no rig overlay.
const EQUIPMENT_SETTINGS = "/settings/equipment"

function NewProjectForm({ initialSubjects, initialRigIds, onCreated, onClose }: { initialSubjects: Subject[]; initialRigIds: string[]; onCreated?: (id: string, revision: number, name: string) => void; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const navigate = useNavigate()
  const [name, setName] = useState("")
  const [notes, setNotes] = useState("")
  const [subjects, setSubjects] = useState<Subject[]>(initialSubjects)
  const [rigIds, setRigIds] = useState<string[]>(initialRigIds)
  const [asking, setAsking] = useState(false)
  // The Project folder: the library default pre-fills it, and the user can pick another (PREP-FR-22). Saved after Create, on the new Project's View settings.
  const [picked, setPicked] = useState<NativePathWire | undefined>(undefined)
  const [pickFailed, setPickFailed] = useState<string | null>(null)
  const folder = useProjectFolder({ projectId: null, profileId: null, saved: null, picked, onPick: setPicked })
  const choose = async () => {
    const result = await library.libraryPickFolder()
    if (!result.ok) setPickFailed(failureMessage(m, result.failure))
    else if (result.data) {
      setPickFailed(null)
      setPicked(result.data)
    }
  }
  // Once Create succeeds the draft is saved, never discarded: closing asks nothing, and a caller with `onCreated` closes the sheet itself.
  const created = useRef(false)
  const rigs = useQuery(equipmentQuery())
  const rigsFailure = rigs.error ? failureOf(rigs.error) : null
  // One resolved selection feeds the picker, the required-field check and the payload: a rig that is not saved is none of them.
  const savedRigs = rigs.data
  const selectedRigIds = savedRigs ? rigIds.filter((id) => savedRigs.some((rig) => rig.id === id)) : []
  // Goals are set once for the sheet and copied to every subject on Create; a template copies its values in (PRJ-FR-01/03).
  const [goals, setGoals] = useState<GoalDraft>(NO_GOALS)
  // The template the goals were copied from: the Project remembers it, so a subject added later with no goals gets its goals (PRJ-AC-50).
  const [templateId, setTemplateId] = useState<string | null>(null)
  const templates = useQuery(libraryQuery("goalTemplateList"))
  const templatesFailure = templates.error ? failureOf(templates.error) : null
  const applyTemplate = (id: string) => {
    const template = templates.data?.find((t) => t.id === id)
    if (template) {
      setGoals(draftOf(template))
      setTemplateId(template.id)
    }
  }
  const addRig = (id: string) => setRigIds((ids) => [...ids, id])
  const goalError = goals.values.map((goal) => goalKindsError(m, goal)).find(Boolean)
  const label = m.newproject_create()
  const routable = useRoutable()
  const AddRig = useAddRig()
  // The fix sits next to the reason only when there is no rig to pick at all: the rig form overlay (keeps this draft) where the shell supplies one, else a link to Equipment when that route exists.
  const noRigsToPick = savedRigs?.length === 0
  // The library refuses a Project without a subject or a rig (project_create), so Create says so first.
  const missing = name.trim() === "" ? m.project_name_required() : subjects.length === 0 ? m.project_subject_required() : selectedRigIds.length === 0 ? m.project_rig_required() : (folder.error ?? (goalError ?? null))
  // Escape, an outside click or Cancel on a typed draft asks before it is thrown away.
  const dirty = name.trim() !== "" || notes.trim() !== "" || rigIds.length !== initialRigIds.length || rigIds.some((id) => !initialRigIds.includes(id)) || goals.values.length > 0 || subjects.length !== initialSubjects.length || subjects.some((s, i) => s.targetId !== initialSubjects[i]?.targetId)
  // The Project exists once Create succeeds, so a folder that cannot be saved is reported and the user sets it from Edit View settings.
  const saveFolder = async (id: string, parent: NativePathWire, mode: ViewMode) => {
    const inputs = await library.projectInputs(id)
    const saved = inputs.ok ? await projectWrite(client, () => library.projectSetViewSettings(id, inputs.data.desired.revision, { ...inputs.data.desired.settings, parent, mode })) : inputs
    if (!saved.ok) toast({ message: failureMessage(m, saved.failure) })
  }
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
          selectedRigIds,
          goalInputsOf(goals, subjects.map((s) => s.targetId)),
          templateId,
        ),
      )
      if (result.ok) {
        created.current = true
        if (folder.parent) await saveFolder(result.data.id, folder.parent, modeFor("symlinks", null, { changed: true, recommendation: folder.recommendation }))
        if (onCreated) onCreated(result.data.id, result.data.revision, result.data.name)
        else void navigate({ to: "/projects/$projectId", params: { projectId: result.data.id } })
      }
      return result
    },
  }
  return (
    <>
    <FormDialog open onOpenChange={(next) => !next && (created.current ? !onCreated && onClose() : dirty ? setAsking(true) : onClose())} title={m.newproject_title()} size="md" confirm={create}>
      <TextField label={m.newproject_field_name()} value={name} onChange={setName} placeholder={m.newproject_name_placeholder()} autoFocus required />
      <SubjectsField subjects={subjects} onChange={setSubjects} />
      <TextField
        label={m.project_view_folder()}
        value={folder.parent ? pathText(folder.parent) : ""}
        placeholder={m.apply_blocker_no_view_folder()}
        onChange={() => undefined}
        readOnly
        mono
        error={pickFailed ?? folder.error ?? folder.defaultNote}
        action={<ActionButton action={{ id: "choose-project-folder", label: m.verb_choose(), opensDialog: true, run: choose }} />}
      />
      {folder.recommendation ? <LinkChipView recommendation={folder.recommendation} /> : null}
      {rigs.error ? (
        <ActionError message={rigsFailure ? readFailureMessage(m, rigsFailure) : m.action_failure_unreachable()} onRetry={() => void rigs.refetch()} />
      ) : (
        <ChoiceListField
          label={m.project_rigs()}
          value={selectedRigIds}
          options={(rigs.data ?? []).map((rig) => ({ value: rig.id, label: rig.colorKind ? `${rig.name} · ${rig.colorKind === "mono" ? m.equipment_mono() : m.equipment_osc()}` : rig.name }))}
          onChange={setRigIds}
          empty={rigs.isPending ? m.common_loading() : <NoSavedRigs onCreated={addRig} />}
        />
      )}
      <GoalValuesEditor
        values={goals.values}
        channels={[]}
        onChange={(values) => setGoals((was) => ({ ...was, values }))}
        templates={{ items: (templates.data ?? []).map((t) => ({ id: t.id, label: t.builtin ? t.name : m.newproject_template_yours({ name: t.name }) })), apply: applyTemplate }}
      />
      {templates.error ? (
        <ActionError
          message={m.newproject_templates_failed({ reason: templatesFailure ? readFailureMessage(m, templatesFailure) : m.action_failure_unreachable() })}
          onRetry={() => void templates.refetch()}
        />
      ) : null}
      <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} />
      {/* Why Create does nothing, in words next to the form: the blockers preview alone is invisible until hovered. */}
      {/* A live region that is always mounted: one mounted with its text is not announced. Its text changes only when the reason does, so typing does not re-announce. */}
      <p role="status" data-testid="create-blocked-reason">
        {dirty && missing ? (
          <>
            {m.actions_blocked({ action: label })} · {missing}
            {noRigsToPick ? AddRig ? <AddRig onCreated={addRig} /> : routable(EQUIPMENT_SETTINGS) ? <PlaceLink link={{ to: EQUIPMENT_SETTINGS }}>{m.rigs_add_one()}</PlaceLink> : null : null}
          </>
        ) : null}
      </p>
    </FormDialog>
    {asking ? (
      <ConfirmDialog
        open
        onOpenChange={(next) => !next && setAsking(false)}
        title={m.newproject_discard_title()}
        summary={m.newproject_discard_summary()}
        confirm={{ label: m.naming_discard(), kind: "destructive" }}
        onConfirm={() => onClose()}
      />
    ) : null}
    </>
  )
}
