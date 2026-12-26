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
 * The editor holds one goal per channel and unit (time or frames), the
 * no-filter channel included, each with its own FWHM limit (PRJ-FR-03,
 * D-W90), as a Project's goal editor does (`draftOfSpecs`). It also sets the
 * deadline a Project's subjects get when the template is applied (none, a
 * Finish-by night, or the Target's season) and the panel balance band
 * (PRJ-FR-23, PRJ-FR-24); a Project keeps what it copied when the template
 * changes.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Plus } from "lucide-react"
import { useState } from "react"
import { type DeadlineRule, type GoalSpec, type GoalTemplate, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Column, MenuItem } from "@/components/app/contracts"
import { NumberField, TextField } from "@/components/app/fields"
import { fieldBlockers, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { type DeadlineDraft, DeadlineFields, deadlineError, deadlineText, draftOfDeadline, ruleOfDraft } from "@/components/domain/deadline-fields"
import { draftOfSpecs, goalKindsError, GoalValuesEditor, specsOf } from "@/components/domain/goal-fields"
import { ListSection, SettingsPage } from "@/components/templates/settings-page"
import { formatCount, formatHours, formatList, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { Read } from "./parts"
import { goalTemplatesQuery, settingsWrite } from "./queries"

function specText(m: Messages, spec: GoalSpec): string {
  const fwhm = (spec.qualityBars ?? []).find((c) => c.criterion === "max_fwhm_median")
  const limit = fwhm?.criterion === "max_fwhm_median" && fwhm.maxArcsec !== null ? m.domain_quality_max_fwhm({ arcsec: numberText(fwhm.maxArcsec) }) : null
  const usable = (spec.qualityBars ?? []).some((c) => c.criterion === "usable_only") ? m.status_usable() : null
  const amount = spec.kind === "integration" ? formatHours(spec.goalSeconds) : m.target_goal_frames({ count: formatCount(spec.goalFrames) })
  return m.domain_goal_line({ channel: spec.channel ?? m.domain_template_osc_broadband_channel(), amounts: [amount, usable, limit].filter((part): part is string => part !== null).join(" · ") })
}

function columns(m: Messages): Column<GoalTemplate>[] {
  return [
    { id: "name", header: m.site_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (t) => shownName(m, t), cell: (t) => shownName(m, t) },
    { id: "goals", header: m.template_goals(), truncate: true, sortValue: (t) => t.goals.length, cell: (t) => (t.goals.length > 0 ? formatList(t.goals.map((g) => specText(m, g))) : m.projects_no_goals()) },
    { id: "deadline", header: m.deadline_label(), truncate: true, sortValue: (t) => deadlineText(m, t.deadline), cell: (t) => deadlineText(m, t.deadline) },
    { id: "band", header: m.project_panel_band_title(), align: "right", sortValue: (t) => t.balanceBandPercent, cell: (t) => m.domain_balance_setting({ pct: formatCount(t.balanceBandPercent) }) },
  ]
}

/** What the editor opens with; an edit keeps only the template id and reads the template from the current read. */
// Built-ins are stored with their English name; only these two have catalogue keys (LIB-FR-21).
function shownName(m: Messages, t: GoalTemplate): string {
  if (!t.builtin) return t.name
  return t.name === "OSC broadband" ? m.domain_template_osc_broadband() : t.name === "OSC dual-band" ? m.domain_template_osc_dualband() : t.name
}

type Editing = { templateId: string | null; duplicateOf?: string; name: string; goals: GoalSpec[]; deadline: DeadlineRule | null; band: number | null } | null

export function GoalTemplatesPage() {
  const m = useMessages()
  const client = useQueryClient()
  const templates = useQuery(goalTemplatesQuery())
  const [editing, setEditing] = useState<Editing>(null)
  const edited = editing?.templateId ? templates.data?.find((t) => t.id === editing.templateId) : undefined
  const duplicate = (t: GoalTemplate): MenuItem => ({ id: "duplicate-template", label: m.template_duplicate(), opensDialog: true, run: () => setEditing({ templateId: null, duplicateOf: shownName(m, t), name: m.template_copy_name({ name: shownName(m, t) }), goals: t.goals, deadline: t.deadline, band: t.balanceBandPercent }) })
  const builtinActions = (t: GoalTemplate): MenuItem[] => [duplicate(t)]
  const ownActions = (t: GoalTemplate): MenuItem[] => [
    { id: "edit-template", label: m.settings_edit(), opensDialog: true, run: () => setEditing({ templateId: t.id, name: t.name, goals: t.goals, deadline: t.deadline, band: t.balanceBandPercent }) },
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
              table={{ label: m.template_table_caption_built_in(), rows: all.filter((t) => t.builtin), columns: columns(m), getRowId: (t) => t.id, rowLabel: (t) => shownName(m, t), rowActions: builtinActions }}
            />
            <ListSection
              title={m.template_yours()}
              add={{ id: "new-template", label: m.template_new(), icon: Plus, opensDialog: true, run: () => setEditing({ templateId: null, name: "", goals: [], deadline: null, band: null }) }}
              table={{ label: m.template_table_caption_yours(), rows: all.filter((t) => !t.builtin), columns: columns(m), getRowId: (t) => t.id, rowLabel: (t) => shownName(m, t), rowActions: ownActions, empty: m.template_none_yours() }}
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
  const start = draftOfSpecs(editing.goals)
  const { values, set, shown } = useDialogForm(open, () => ({ name: editing.name, goals: start.values, deadline: draftOfDeadline(editing.deadline), band: editing.band as number | null }))
  const label = m.settings_save()
  const name = values.name.trim()
  const goalError = values.goals.map((goal) => goalKindsError(m, goal)).find(Boolean)
  const errors = {
    name: !name ? m.settings_name_required() : taken.some((other) => other.toLowerCase() === name.toLowerCase()) ? m.settings_name_taken() : undefined,
    goals: goalError,
    deadline: deadlineError(m, values.deadline, true),
    band: values.band !== null && !(Number.isInteger(values.band) && values.band >= 0 && values.band <= 100) ? m.project_panel_band_invalid() : undefined,
  }
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title={template ? m.settings_edit_title({ name: template.name }) : editing.duplicateOf ? m.common_duplicate_title({ name: editing.duplicateOf }) : m.template_new()}
      confirm={{
        id: "save-goal-template",
        label,
        kind: "primary",
        run: () => settingsWrite(client, () => library.goalTemplateSave(template?.id ?? null, name, specsOf({ values: values.goals, kept: start.kept }), ruleOfDraft(values.deadline), values.band, template?.revision ?? null)),
      }}
    >
      <TextField label={m.site_name()} value={values.name} onChange={(next) => set({ name: next })} field="name" error={shown(errors, "name")} autoFocus />
      <GoalValuesEditor values={values.goals} channels={[]} noFilterLabel={m.domain_template_osc_broadband_channel()} onChange={(goals) => set({ goals })} />
      <DeadlineFields m={m} draft={values.deadline} rule onChange={(deadline: DeadlineDraft) => set({ deadline })} field="deadline" error={shown(errors, "deadline")} />
      <NumberField label={m.template_band_label()} unit="%" min={0} max={100} step={1} value={values.band} onChange={(band) => set({ band })} field="band" error={shown(errors, "band")} />
    </FormDialog>
  )
}
