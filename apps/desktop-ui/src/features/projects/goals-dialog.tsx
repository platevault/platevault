/**
 * Goals… (065 PRJ-FR-03/04, J20 S4): edit the goals of an open Project, one
 * editor per subject and, in a mosaic, per panel group. Save replaces the
 * whole list (`project_set_goals`) at the revision the dialog read; "From
 * template" copies a template into one scope at once
 * (`project_apply_goal_template`): the library gives the template's values to
 * the saved goals it also sets, adds the rest and leaves the other saved goals
 * alone, so the dialog asks first when that scope has saved or unsaved goals
 * and names the ones that stay. A scope's list is frozen when the dialog
 * opens, and a saved goal of a panel the panel list does not know yet still
 * gets a scope, so Save never drops it. Each write names the revision the dialog holds, so a stale edit is
 * refused: the dialog closes on the re-read and says why, as Subjects and
 * rigs… does. A failed Save keeps the draft.
 *
 * shortcut: the library keeps one quality bar per subject (backend bead
 * astro_plan-pk3j0), so the rows of a scope share one FWHM limit, and the
 * limit of a scope is the one its goals carry; lift this with that bead.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, failureOf, type GoalInput, type GoalSpec, library, type LibraryFailure, type Project } from "@/api/ipc"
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

/**
 * One scope per subject, and one per panel group for each subject when the
 * Project is a mosaic. A group the goals name but the panel list lacks (the
 * two reads can be at different revisions) gets a scope too, so Save keeps
 * its goals; `missing` names it.
 */
function scopesOf(project: Project, panels: readonly GoalPanel[], panelLabel: (subject: string, panel: string) => string, missing: string): Scope[] {
  const known = new Set(panels.map((p) => p.id))
  const unknown = [...new Set(project.goals.flatMap((g) => (g.groupId && !known.has(g.groupId) ? [g.groupId] : [])))]
  const groups = [...panels, ...unknown.map((id) => ({ id, name: missing }))]
  return project.subjects.flatMap((s) => {
    const name = s.name ?? s.designation
    return [
      { key: keyOf(s.id, null), targetId: s.targetId, subjectId: s.id, groupId: null, label: name },
      ...groups.map((p) => ({ key: keyOf(s.id, p.id), targetId: s.targetId, subjectId: s.id, groupId: p.id, label: panelLabel(name, p.name) })),
    ]
  })
}

function savedOf(project: Project, scopes: readonly Scope[]): Record<string, GoalSpec[]> {
  return Object.fromEntries(scopes.map((s) => [s.key, project.goals.filter((g) => g.subjectId === s.subjectId && (g.groupId ?? null) === s.groupId).map(specOf)]))
}

function draftsOf(saved: Record<string, GoalSpec[]>): Record<string, GoalDraft> {
  return Object.fromEntries(Object.entries(saved).map(([key, specs]) => [key, draftOfSpecs(specs)]))
}

const sameGoal = (a: GoalSpec, b: GoalSpec) => a.kind === b.kind && (a.kind === "quality_bar" ? b.kind === "quality_bar" && a.criterion.criterion === b.criterion.criterion : a.channel === (b.kind === "quality_bar" ? undefined : b.channel))

export function GoalsDialog({ project, panels, onClose }: { project: Project; panels: readonly GoalPanel[]; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // The scopes, revision and saved goals the dialog holds, moved on by each template it applies; a re-read underneath never changes them.
  const [scopes] = useState(() => scopesOf(project, panels, (subject, panel) => m.project_goals_scope_panel({ subject, panel }), m.project_group_missing()))
  const [revision, setRevision] = useState(project.revision)
  const [saved, setSaved] = useState(() => savedOf(project, scopes))
  const [drafts, setDrafts] = useState(() => draftsOf(saved))
  const [pending, setPending] = useState<{ scope: Scope; templateId: string; name: string; keeps: string[] } | null>(null)
  const [applyFailed, setApplyFailed] = useState<{ scope: Scope; templateId: string; failure: LibraryFailure } | null>(null)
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
      setApplyFailed(null)
      setRevision(result.data.revision)
      // The scope shows what the library now holds for it; the edits in the other scopes stay as they are.
      const fresh = savedOf(result.data, [scope])[scope.key] ?? []
      setSaved((was) => ({ ...was, [scope.key]: fresh }))
      setDrafts((was) => ({ ...was, [scope.key]: draftOfSpecs(fresh) }))
    }
    return result
  }
  const applyAtOnce = async (scope: Scope, templateId: string) => {
    const result = await applyTemplate(scope, templateId)
    if (!result.ok) setApplyFailed({ scope, templateId, failure: result.failure })
  }
  const goalName = (goal: GoalSpec) => {
    if (goal.kind === "quality_bar") {
      const c = goal.criterion
      return m.project_goals_keep_bar({ criterion: c.criterion === "usable_only" ? m.goal_usable_frames() : m.domain_quality_max_fwhm({ arcsec: c.maxArcsec === null ? "–" : String(c.maxArcsec) }) })
    }
    const channel = goal.channel ?? m.palette_session_no_filter()
    return goal.kind === "frame_count" ? m.project_goals_keep_frames({ channel }) : m.project_goals_keep_hours({ channel })
  }
  const askTemplate = (scope: Scope, templateId: string) => {
    const draft = draftOf(scope)
    const stored = saved[scope.key] ?? []
    // Saved goals, the bars included, change at once; unsaved rows are discarded: either way, ask first.
    const hasGoals = stored.length > 0 || draft.values.length > 0 || draft.kept.length > 0 || draft.bars.length > 0 || draft.maxArcsec !== null
    const template = templates.data?.find((t) => t.id === templateId)
    if (!hasGoals) return void applyAtOnce(scope, templateId)
    const keeps = [...new Set(stored.filter((g) => !(template?.goals ?? []).some((t) => sameGoal(t, g))).flatMap((g) => goalName(g) ?? []))]
    setPending({ scope, templateId, name: template?.name ?? templateId, keeps })
  }

  const label = m.settings_save()
  // One channel can carry an hours goal and a frames goal, never two of one kind.
  const duplicateError = (values: GoalDraft["values"]) => {
    const twice = values.find((v, i) => values.some((w, j) => j < i && w.channel === v.channel && (w.frameCount !== null) === (v.frameCount !== null)))
    return twice ? m.project_goals_duplicate({ channel: twice.channel ?? m.palette_session_no_filter() }) : undefined
  }
  const goalError = scopes.flatMap((s) => [...draftOf(s).values.map((goal) => goalKindsError(m, goal)), duplicateError(draftOf(s).values)]).find(Boolean)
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
              {applyFailed?.scope.key === scope.key ? (
                <ActionError message={m.project_goals_template_failed({ reason: failureMessage(m, applyFailed.failure) })} onRetry={() => askTemplate(scope, applyFailed.templateId)} />
              ) : null}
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
          summary={[m.project_goals_replace_summary(), ...(pending.keeps.length > 0 ? [m.project_goals_template_keeps({ goals: pending.keeps.join(", ") })] : [])].join(" ")}
          confirm={{ label: m.goal_apply_template(), kind: "destructive" }}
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
