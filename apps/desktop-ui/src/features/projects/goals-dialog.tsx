/**
 * Goals… (065 PRJ-FR-03/04, J20 S4): edit the goals of an open Project, one
 * editor per subject and, in a mosaic, per panel group. Save replaces the
 * whole list (`project_set_goals`) at the revision the dialog read; "From
 * template" copies a template into one scope at once
 * (`project_apply_goal_template`) and asks first when that scope already has
 * goals. Each write names the revision the dialog holds, so a stale edit is
 * refused: the dialog closes on the re-read and says why, as Subjects and
 * rigs… does. A failed Save keeps the draft.
 *
 * shortcut: the library keeps one quality bar per subject (backend bead
 * astro_plan-pk3j0), so the rows of a scope share one FWHM limit, and the
 * limit of a scope is the one its goals carry; lift this with that bead.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, failureOf, type GoalInput, library, type Project } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { ConfirmDialog } from "@/components/app/confirm-dialog"
import { ActionError, toast } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { goalKindsError, GoalValuesEditor } from "@/components/domain/goal-fields"
import { draftOfSpecs, type GoalDraft, specOf, specsOf } from "./goal-draft"
import { projectWrite } from "./queries"

export interface GoalPanel {
  id: string
  name: string
}

interface Scope {
  key: string
  targetId: string
  subjectId: string
  groupId: string | null
  label: string
}

const keyOf = (subjectId: string, groupId: string | null) => `${subjectId}|${groupId ?? ""}`

/** One scope per subject, and one per panel group for each subject when the Project is a mosaic. */
function scopesOf(project: Project, panels: readonly GoalPanel[], panelLabel: (subject: string, panel: string) => string): Scope[] {
  return project.subjects.flatMap((s) => {
    const name = s.name ?? s.designation
    return [
      { key: keyOf(s.id, null), targetId: s.targetId, subjectId: s.id, groupId: null, label: name },
      ...panels.map((p) => ({ key: keyOf(s.id, p.id), targetId: s.targetId, subjectId: s.id, groupId: p.id, label: panelLabel(name, p.name) })),
    ]
  })
}

function draftsOf(project: Project, scopes: readonly Scope[]): Record<string, GoalDraft> {
  return Object.fromEntries(scopes.map((s) => [s.key, draftOfSpecs(project.goals.filter((g) => g.subjectId === s.subjectId && (g.groupId ?? null) === s.groupId).map(specOf))]))
}

export function GoalsDialog({ project, panels, onClose }: { project: Project; panels: readonly GoalPanel[]; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const scopes = scopesOf(project, panels, (subject, panel) => m.project_goals_scope_panel({ subject, panel }))
  // The revision the dialog holds, moved on by each template it applies; a re-read underneath never changes it.
  const [revision, setRevision] = useState(project.revision)
  const [drafts, setDrafts] = useState(() => draftsOf(project, scopes))
  const [pending, setPending] = useState<{ scope: Scope; templateId: string; name: string } | null>(null)
  const templates = useQuery(libraryQuery("goalTemplateList"))
  const templatesFailure = templates.error ? failureOf(templates.error) : null
  const draftOf = (scope: Scope): GoalDraft => drafts[scope.key] ?? { values: [], kept: [], bars: [], maxArcsec: null }
  const change = (scope: Scope, patch: Partial<GoalDraft>) => setDrafts((was) => ({ ...was, [scope.key]: { ...draftOf(scope), ...patch } }))

  const closeOnConflict = (result: ActionResult<Project>) => {
    if (!result.ok && result.failure.source === "library" && result.failure.error.code === "conflict") {
      toast({ message: failureMessage(m, result.failure) })
      onClose()
    }
    return result
  }

  const applyTemplate = async (scope: Scope, templateId: string): Promise<ActionResult<Project>> => {
    const result = closeOnConflict(await projectWrite(client, () => library.projectApplyGoalTemplate(project.id, revision, templateId, scope.targetId, scope.groupId)))
    if (result.ok) {
      setRevision(result.data.revision)
      // The scope shows what the library now holds for it; the edits in the other scopes stay as they are.
      const fresh = draftsOf(result.data, scopes)
      setDrafts((was) => ({ ...was, [scope.key]: fresh[scope.key] ?? draftOf(scope) }))
    }
    return result
  }
  const askTemplate = (scope: Scope, templateId: string) => {
    const hasGoals = draftOf(scope).values.length > 0 || draftOf(scope).kept.length > 0
    if (hasGoals) setPending({ scope, templateId, name: templates.data?.find((t) => t.id === templateId)?.name ?? templateId })
    else void applyTemplate(scope, templateId)
  }

  const label = m.settings_save()
  const goalError = scopes.flatMap((s) => draftOf(s).values.map((goal) => goalKindsError(m, goal))).find(Boolean)
  const save: Action = {
    id: "save-goals",
    label,
    kind: "primary",
    unavailable: goalError ? { action: m.actions_blocked({ action: label }), reason: goalError, blockers: [] } : undefined,
    run: async () => {
      const goals: GoalInput[] = scopes.flatMap((s) => specsOf(draftOf(s)).map((spec): GoalInput => ({ targetId: s.targetId, ...(s.groupId ? { groupId: s.groupId } : {}), ...spec })))
      return closeOnConflict(await projectWrite(client, () => library.projectSetGoals(project.id, revision, goals)))
    },
  }

  return (
    <>
      <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_goals_edit()} size="md" confirm={save}>
        {scopes.map((scope) => {
          const draft = draftOf(scope)
          return (
            <section key={scope.key} aria-label={scope.label}>
              <h3 className="text-sm font-medium">{scope.label}</h3>
              <GoalValuesEditor
                values={draft.values}
                channels={[]}
                onChange={(values) => change(scope, { values })}
                templates={{ items: (templates.data ?? []).map((t) => ({ id: t.id, label: t.builtin ? t.name : m.newproject_template_yours({ name: t.name }) })), apply: (id) => askTemplate(scope, id) }}
                bar={{ maxArcsec: draft.maxArcsec, onChange: (maxArcsec) => change(scope, { maxArcsec }) }}
              />
            </section>
          )
        })}
        {templates.error ? (
          <ActionError message={m.newproject_templates_failed({ reason: templatesFailure ? failureMessage(m, templatesFailure) : m.action_failure_unreachable() })} onRetry={() => void templates.refetch()} />
        ) : null}
      </FormDialog>
      {pending ? (
        <ConfirmDialog
          open
          onOpenChange={(next) => !next && setPending(null)}
          title={m.project_goals_replace_title({ scope: pending.scope.label, template: pending.name })}
          summary={m.project_goals_replace_summary()}
          confirm={{ label: m.project_goals_replace_confirm(), kind: "destructive" }}
          onConfirm={async () => {
            const result = await applyTemplate(pending.scope, pending.templateId)
            if (result.ok) setPending(null)
            return result
          }}
        />
      ) : null}
    </>
  )
}
