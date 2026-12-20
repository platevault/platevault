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
 * Each goal row carries its own quality bar (PRJ-FR-03, D-W90).
 * Each subject also has a deadline editor (PRJ-FR-23): none, a Finish-by night,
 * or the Target's season window, which a Target visible all year does not
 * offer. Save sends the goals, then each changed deadline, each at the
 * revision the one before returned.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, failureOf, type GoalInput, type GoalSpec, library, type LibraryFailure, type Project } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { ConfirmDialog } from "@/components/app/confirm-dialog"
import { ActionError, toast } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage, readFailureMessage } from "@/components/app/run-result"
import { type DeadlineDraft, DeadlineFields, deadlineError, draftOfDeadline, subjectDeadlineOf } from "@/components/domain/deadline-fields"
import { draftOfSpecs, type GoalDraft, goalKindsError, GoalValuesEditor, specsOf } from "@/components/domain/goal-fields"
import { specOf } from "./goal-draft"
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

export function GoalsDialog({ project, panels, onClose }: { project: Project; panels: readonly GoalPanel[]; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // The scopes, revision and saved goals the dialog holds, moved on by each template it applies; a re-read underneath never changes them.
  const [scopes] = useState(() => scopesOf(project, panels, (subject, panel) => m.project_goals_scope_panel({ subject, panel }), m.project_group_missing()))
  const [revision, setRevision] = useState(project.revision)
  const [saved, setSaved] = useState(() => savedOf(project, scopes))
  const [drafts, setDrafts] = useState(() => draftsOf(saved))
  const [pending, setPending] = useState<{ scope: Scope; templateId: string; name: string; unsaved: boolean } | null>(null)
  const [applyFailed, setApplyFailed] = useState<{ scope: Scope; templateId: string; failure: LibraryFailure } | null>(null)
  const [deadlines, setDeadlines] = useState<Record<string, DeadlineDraft>>(() => Object.fromEntries(project.subjects.map((s) => [s.id, draftOfDeadline(s.deadline)])))
  const [savedDeadlines, setSavedDeadlines] = useState(deadlines)
  // Each subject's own season window, read once for the Target; none comes back for a Target visible all year.
  const seasons = useQueries({ queries: project.subjects.map((s) => libraryQuery("targetSeasonWindow", s.targetId)) })
  const templates = useQuery(libraryQuery("goalTemplateList"))
  const templatesFailure = templates.error ? failureOf(templates.error) : null
  const draftOf = (scope: Scope): GoalDraft => drafts[scope.key] ?? { values: [], kept: [] }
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
      // Applying copies the template's deadline onto the subject; show what it set.
      const subject = result.data.subjects.find((s) => s.id === scope.subjectId)
      const copied = subject ? draftOfDeadline(subject.deadline) : null
      if (copied && JSON.stringify(copied) !== JSON.stringify(savedDeadlines[scope.subjectId])) {
        setSavedDeadlines((was) => ({ ...was, [scope.subjectId]: copied }))
        setDeadlines((was) => ({ ...was, [scope.subjectId]: copied }))
      }
    }
    return result
  }
  const applyAtOnce = async (scope: Scope, templateId: string) => {
    const result = await applyTemplate(scope, templateId)
    if (!result.ok) setApplyFailed({ scope, templateId, failure: result.failure })
  }
  const askTemplate = (scope: Scope, templateId: string) => {
    const draft = draftOf(scope)
    const stored = saved[scope.key] ?? []
    // Saved goals change at once; unsaved rows are discarded: either way, ask first.
    const hasGoals = stored.length > 0 || draft.values.length > 0 || draft.kept.length > 0
    const template = templates.data?.find((t) => t.id === templateId)
    if (!hasGoals) return void applyAtOnce(scope, templateId)
    setPending({ scope, templateId, name: template?.name ?? templateId, unsaved: JSON.stringify(draft) !== JSON.stringify(draftOfSpecs(stored)) })
  }

  const label = m.settings_save()
  // One channel can carry an hours goal and a frames goal, never two of one kind.
  const duplicateError = (values: GoalDraft["values"]) => {
    const twice = values.find((v, i) => values.some((w, j) => j < i && w.channel === v.channel && (w.frameCount !== null) === (v.frameCount !== null)))
    return twice ? m.project_goals_duplicate({ channel: twice.channel ?? m.palette_session_no_filter() }) : undefined
  }
  const deadlineProblem = project.subjects.map((s) => deadlineError(m, deadlines[s.id] ?? draftOfDeadline(null), false)).find(Boolean)
  const goalError = deadlineProblem ?? scopes.flatMap((s) => [...draftOf(s).values.map((goal) => goalKindsError(m, goal)), duplicateError(draftOf(s).values)]).find(Boolean)
  const save: Action = {
    id: "save-goals",
    label,
    kind: "primary",
    unavailable: goalError ? { action: m.actions_blocked({ action: label }), reason: goalError, blockers: [] } : undefined,
    run: async () => {
      const goals: GoalInput[] = scopes.flatMap((s) => specsOf(draftOf(s)).map((spec): GoalInput => ({ targetId: s.targetId, ...(s.groupId ? { groupId: s.groupId } : {}), ...spec })))
      let result = closeOnConflict(await projectWrite(client, () => library.projectSetGoals(project.id, revision, goals)))
      // Each write names the revision the one before it returned, so a deadline that fails leaves the rest saved and a retry sends only what is left.
      for (const subject of project.subjects) {
        const draft = deadlines[subject.id]
        if (!result.ok || !draft || JSON.stringify(draft) === JSON.stringify(savedDeadlines[subject.id])) continue
        setRevision(result.data.revision)
        const at = result.data.revision
        result = closeOnConflict(await projectWrite(client, () => library.projectSetSubjectDeadline(project.id, at, subject.targetId, subjectDeadlineOf(draft))))
        if (result.ok) setSavedDeadlines((was) => ({ ...was, [subject.id]: draft }))
      }
      if (result.ok) setRevision(result.data.revision)
      return result
    },
  }

  return (
    <>
      <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_goals_edit()} size="md" confirm={save}>
        {project.subjects.map((subject, i) => {
          const name = subject.name ?? subject.designation
          const window = seasons[i]?.data
          const draft = deadlines[subject.id] ?? draftOfDeadline(null)
          return (
            <section key={subject.id} aria-label={m.project_deadline_of({ subject: name })}>
              <h3 className="text-sm font-medium">{m.project_deadline_of({ subject: name })}</h3>
              <DeadlineFields m={m} draft={draft} season={window?.kind === "season" ? { from: window.from, to: window.to } : null} onChange={(next) => setDeadlines((was) => ({ ...was, [subject.id]: next }))} error={deadlineError(m, draft, false)} />
            </section>
          )
        })}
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
              />
              {applyFailed?.scope.key === scope.key ? (
                <ActionError message={m.project_goals_template_failed({ reason: failureMessage(m, applyFailed.failure) })} onRetry={() => askTemplate(scope, applyFailed.templateId)} />
              ) : null}
            </section>
          )
        })}
        {templates.error ? (
          <ActionError message={m.newproject_templates_failed({ reason: templatesFailure ? readFailureMessage(m, templatesFailure) : m.action_failure_unreachable() })} onRetry={() => void templates.refetch()} />
        ) : null}
      </FormDialog>
      {pending ? (
        <ConfirmDialog
          open
          onOpenChange={(next) => !next && setPending(null)}
          title={m.project_goals_replace_title({ scope: pending.scope.label, template: pending.name })}
          summary={pending.unsaved ? m.project_goals_unsaved_lost() : undefined}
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
