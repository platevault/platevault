/**
 * Settings › Goal templates (PRJ-FR-03, PRJ-FR-04): the built-in templates,
 * then the user's own (`goal_template_list`). A template is a list of
 * goals; a Project copies its values when it applies one and keeps them
 * when the template changes or goes.
 *
 * - New template… and Duplicate open the editor; Edit… changes one of the
 *   user's templates over its revision (`goal_template_save`). Built-in
 *   templates are read-only.
 * - Delete removes one of the user's templates at its revision
 *   (`goal_template_delete`) after a confirmation.
 *
 * The editor holds one goal per channel (time or frames), each with its own
 * FWHM limit (PRJ-FR-03, D-W90). A goal with no channel is kept as it was and
 * is not edited here.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Plus } from "lucide-react"
import { useState } from "react"
import { type GoalSpec, type GoalTemplate, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Column, MenuItem } from "@/components/app/contracts"
import { TextField } from "@/components/app/fields"
import { blockedByErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { type GoalChannel, GOAL_CHANNELS, type GoalTemplateValue, goalKindsError, GoalValuesEditor, specOfValue, valueOfSpec } from "@/components/domain/goal-fields"
import { ListSection, SettingsPage } from "@/components/templates/settings-page"
import { formatCount, formatHours, formatList, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { Read } from "./parts"
import { goalTemplatesQuery, settingsWrite } from "./queries"

function specText(m: Messages, spec: GoalSpec): string {
  const fwhm = (spec.qualityBars ?? []).find((c) => c.criterion === "max_fwhm_median")
  const limit = fwhm?.criterion === "max_fwhm_median" && fwhm.maxArcsec !== null ? m.domain_quality_max_fwhm({ arcsec: numberText(fwhm.maxArcsec) }) : null
  const amount = spec.kind === "integration" ? formatHours(spec.goalSeconds) : m.target_goal_frames({ count: formatCount(spec.goalFrames) })
  return m.domain_goal_line({ channel: spec.channel ?? "–", amounts: [amount, limit].filter((part): part is string => part !== null).join(" · ") })
}

function columns(m: Messages): Column<GoalTemplate>[] {
  return [
    { id: "name", header: m.site_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (t) => t.name, cell: (t) => t.name },
    { id: "goals", header: m.template_goals(), truncate: true, sortValue: (t) => t.goals.length, cell: (t) => (t.goals.length > 0 ? formatList(t.goals.map((g) => specText(m, g))) : m.projects_no_goals()) },
  ]
}

const isChannel = (value: string | null): value is GoalChannel => value !== null && (GOAL_CHANNELS as readonly string[]).includes(value)

/** The editor's rows of a template's goals, each with its own bar; the goals it cannot edit are kept apart. */
function editorValues(goals: GoalSpec[]): { values: GoalTemplateValue[]; kept: GoalSpec[] } {
  const values: GoalTemplateValue[] = []
  const kept: GoalSpec[] = []
  for (const goal of goals) {
    if (!isChannel(goal.channel) || values.some((v) => v.channel === goal.channel)) {
      kept.push(goal)
      continue
    }
    values.push(valueOfSpec(goal, goal.channel))
  }
  return { values, kept }
}

/** The goals a save sends: one per channel row with its own bar, then the kept ones. */
function goalsOf(values: GoalTemplateValue[], kept: GoalSpec[]): GoalSpec[] {
  return [...values.map(specOfValue), ...kept]
}

/** What the editor opens with; an edit keeps only the template id and reads the template from the current read. */
type Editing = { templateId: string | null; name: string; goals: GoalSpec[] } | null

export function GoalTemplatesPage() {
  const m = useMessages()
  const client = useQueryClient()
  const templates = useQuery(goalTemplatesQuery())
  const [editing, setEditing] = useState<Editing>(null)
  const edited = editing?.templateId ? templates.data?.find((t) => t.id === editing.templateId) : undefined
  const duplicate = (t: GoalTemplate): MenuItem => ({ id: "duplicate-template", label: m.template_duplicate(), opensDialog: true, run: () => setEditing({ templateId: null, name: m.template_copy_name({ name: t.name }), goals: t.goals }) })
  const builtinActions = (t: GoalTemplate): MenuItem[] => [duplicate(t)]
  const ownActions = (t: GoalTemplate): MenuItem[] => [
    { id: "edit-template", label: m.settings_edit(), opensDialog: true, run: () => setEditing({ templateId: t.id, name: t.name, goals: t.goals }) },
    duplicate(t),
    { separator: true },
    {
      id: "delete-template",
      label: m.template_delete(),
      kind: "destructive",
      confirm: { title: m.template_delete_title({ name: t.name }), summary: m.template_delete_change({ name: t.name }), confirm: { label: m.template_delete(), kind: "destructive" } },
      run: () => settingsWrite(client, () => library.goalTemplateDelete(t.id, t.revision)),
    },
  ]
  return (
    <SettingsPage title={m.settings_goal_templates()}>
      <Read query={templates} label={m.settings_goal_templates()}>
        {(all) => (
          <>
            <ListSection
              title={m.template_built_in()}
              table={{ label: m.template_table_caption_built_in(), rows: all.filter((t) => t.builtin), columns: columns(m), getRowId: (t) => t.id, rowLabel: (t) => t.name, rowActions: builtinActions }}
            />
            <ListSection
              title={m.template_yours()}
              add={{ id: "new-template", label: m.template_new(), icon: Plus, opensDialog: true, run: () => setEditing({ templateId: null, name: "", goals: [] }) }}
              table={{ label: m.template_table_caption_yours(), rows: all.filter((t) => !t.builtin), columns: columns(m), getRowId: (t) => t.id, rowLabel: (t) => t.name, rowActions: ownActions, empty: m.template_none_yours() }}
            />
          </>
        )}
      </Read>
      {editing && (editing.templateId === null || edited) ? (
        <TemplateDialog
          editing={editing}
          template={edited ?? null}
          taken={(templates.data ?? []).filter((t) => t.id !== editing.templateId).map((t) => t.name)}
          open
          onOpenChange={(open) => !open && setEditing(null)}
        />
      ) : null}
    </SettingsPage>
  )
}

function TemplateDialog({ editing, template, taken, open, onOpenChange }: { editing: NonNullable<Editing>; template: GoalTemplate | null; taken: string[]; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const start = editorValues(editing.goals)
  const { values, set, shown } = useDialogForm(open, () => ({ name: editing.name, goals: start.values }))
  const label = m.settings_save()
  const name = values.name.trim()
  const goalError = values.goals.map((goal) => goalKindsError(m, goal)).find(Boolean)
  const errors = {
    name: !name ? m.settings_name_required() : taken.some((other) => other.toLowerCase() === name.toLowerCase()) ? m.settings_name_taken() : undefined,
    goals: goalError,
  }
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title={template ? m.settings_edit_title({ name: template.name }) : m.template_new()}
      confirm={{
        id: "save-goal-template",
        label,
        kind: "primary",
        unavailable: blockedByErrors(m, label, errors),
        run: () => settingsWrite(client, () => library.goalTemplateSave(template?.id ?? null, name, goalsOf(values.goals, start.kept), template?.revision ?? null)),
      }}
    >
      <TextField label={m.site_name()} value={values.name} onChange={(next) => set({ name: next })} error={shown(errors, "name")} autoFocus />
      <GoalValuesEditor values={values.goals} channels={[]} onChange={(goals) => set({ goals })} />
    </FormDialog>
  )
}
