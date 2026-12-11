/**
 * Add to Project from a Target page (J20 S1, PRJ-FR-19): the user picks an
 * open Project and any of this Target's sessions (Select all picks every
 * available one), the library says what each addition adds
 * (`project_preview_session_addition`), and Add commits exactly those
 * additions (`project_add_session`), one after another, each on this page's
 * Target: the first at the revision the preview read, each next one at the
 * revision the last one returned. A preview on another Target, a session
 * that moved since the coverage read, blocks Add and refreshes the reads.
 * A stale Project or session is refused as `conflict`: every library read
 * refreshes, the dialog stays open with the choice, and the previews read
 * again.
 *
 * With no session picked, Add subject adds the Target alone as a Project
 * subject (`project_set_subjects`), and no session joins the Project.
 *
 * Features never import each other (I6), so this is the Targets area's own
 * dialog over the same commands Library's session Add to Project uses.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useEffect } from "react"
import { type ActionResult, library, type ProjectAdded, type ProjectAddition, type ProjectSummary, type TargetCoverage } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { ChoiceListField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { ActionError, toast } from "@/components/app/feedback"
import { sessionLabel } from "@/components/domain/session-label"
import type { Messages } from "@/lib/i18n"
import { coverageSessions } from "./coverage"
import { readFailure } from "./parts"

/** Every Project by name, Closed ones left out by the library: what Add to Project offers once Open. */
export const openProjectsQuery = () => libraryQuery("projectList", null, false, 0, 1000)

/** The Projects Add to Project can add to. */
export const openProjects = (projects: readonly ProjectSummary[] | null | undefined) => (projects ?? []).filter((p) => p.lifecycle === "open")

/**
 * Commit the previewed additions in order, each at the Project revision the
 * last one returned, and stop at the first refusal. Then, on any success or a
 * `conflict`, refresh every library read: the Target's row, Projects and the previews.
 */
async function addAll(
  client: ReturnType<typeof useQueryClient>,
  targetId: string,
  additions: readonly ProjectAddition[],
  saved: (sessionIds: string[]) => void,
): Promise<ActionResult<ProjectAdded[]>> {
  const done: ProjectAdded[] = []
  let revision = additions[0]?.projectRevision ?? 0
  let failed: ActionResult<ProjectAdded[]> | undefined
  // The page's Target is a subject once an earlier addition in this batch made it one.
  let subject = false
  for (const addition of additions) {
    // Each write names the page's Target: the library refuses a session now on another.
    const result = await library.projectAddSession(addition.session, addition.projectId, revision, targetId, addition.addsSubject && !subject)
    if (!result.ok) {
      failed = result
      break
    }
    done.push(result.data)
    subject = true
    revision = result.data.project.revision
  }
  const conflict = failed !== undefined && !failed.ok && failed.failure.source === "library" && failed.failure.error.code === "conflict"
  // Each saved session is remembered, so a retry sends only the rest.
  if (failed) saved(additions.slice(0, done.length).map((a) => a.session.sessionId))
  if (done.length > 0 || conflict) await client.invalidateQueries({ queryKey: ["library"] })
  return failed ?? { ok: true, data: done }
}

export function AddToProjectDialog({
  projects,
  coverage,
  open,
  onOpenChange,
}: {
  projects: readonly ProjectSummary[]
  /** The Target's `library_target_coverage` read: its sessions are the choices. */
  coverage: CoverageRead
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm<{ projectId: string; sessionIds: string[] | null; saved: string[] }>(open, () => ({ projectId: "", sessionIds: null, saved: [] }))
  const projectId = values.projectId || projects[0]?.id || ""
  const choices = useSessionChoices(m, coverage, open)
  const sessions = choices.state === "ready" ? choices.options : []
  const offered = sessions.filter((s) => !s.disabled && !values.saved.includes(s.value))
  // No session starts picked: Add subject adds the Target alone.
  const chosen = values.sessionIds ?? []
  const picked = offered.filter((s) => chosen.includes(s.value))
  const previews = useQueries({
    queries: picked.map((s) => ({ ...libraryQuery("projectPreviewSessionAddition", s.value, projectId), enabled: open && projectId !== "" })),
  })
  const subjectOnly = picked.length === 0
  const record = useQuery({ ...libraryQuery("projectGet", projectId), enabled: open && projectId !== "" && subjectOnly })
  const targetId = coverage.data?.targetId
  const isSubject = record.data?.subjects.some((s) => s.targetId === targetId) ?? false
  const additions = previews.flatMap((p) => (p.data ? [p.data] : []))
  const previewError = previews.find((p) => p.error)?.error
  // A preview on another Target means a session moved since coverage was read.
  const moved = targetId !== undefined && additions.some((a) => a.targetId !== targetId)
  // Refresh the coverage so the moved session leaves the choices.
  useEffect(() => {
    if (moved) void client.invalidateQueries({ queryKey: ["library"] })
  }, [moved, client])
  const ready = subjectOnly ? !!record.data && !!targetId && !isSubject : additions.length === picked.length && !moved && targetId !== undefined
  const project = projects.find((p) => p.id === projectId)
  const label = subjectOnly ? m.store_label_add_subject() : picked.length > 1 ? m.target_add_sessions({ count: picked.length }) : m.session_add_session()
  const reason =
    choices.state === "failed"
      ? readFailure(m, choices.error)
      : choices.state === "reading"
        ? m.home_reading()
        : sessions.length === 0
          ? m.target_no_sessions()
          : offered.length === 0
            ? m.target_no_available_session()
            : subjectOnly
              ? record.error
                ? readFailure(m, record.error)
                : isSubject
                  ? m.target_select_session()
                  : m.home_reading()
              : previewError
                ? readFailure(m, previewError)
                : moved
                  ? m.target_session_moved()
                  : m.home_reading()
  const unavailable = !ready || !project ? { action: m.actions_blocked({ action: label }), reason, blockers: [] } : undefined
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.session_add_to_project()}
      confirm={{
        id: "add-session",
        label,
        kind: "primary",
        unavailable,
        run: async () => {
          if (!ready || !project || targetId === undefined) return
          if (subjectOnly) {
            const subjects = [...(record.data?.subjects ?? []).map((s) => ({ targetId: s.targetId, name: s.name })), { targetId }]
            const done = await library.projectSetSubjects(project.id, record.data!.revision, subjects)
            await client.invalidateQueries({ queryKey: ["library"] })
            if (done.ok) toast({ message: m.target_subject_added({ project: project.name }) })
            return done
          }
          const result = await addAll(client, targetId, additions, (ids) => set({ saved: [...values.saved, ...ids] }))
          if (result.ok) {
            const total = values.saved.length + picked.length
            toast({
              message:
                total > 1
                  ? m.sessions_added_to_project({ count: total, project: project.name })
                  : m.session_added_to_project({ session: picked[0]?.label ?? "", project: project.name }),
            })
          }
          return result
        },
      }}
    >
      <SelectField label={m.nav_projects()} value={projectId} options={projects.map((p) => ({ value: p.id, label: p.name }))} onChange={(next) => set(next === projectId ? { projectId: next } : { projectId: next, saved: [], sessionIds: null })} />
      <ChoiceListField
        label={m.nav_sessions()}
        value={picked.map((s) => s.value)}
        options={sessions}
        selectAll={m.menu_select_all()}
        onChange={(next) => set({ sessionIds: next })}
      />
      {values.saved.length > 0 ? (
        <p role="status">
          {m.target_sessions_partial({
            added: sessions.filter((s) => values.saved.includes(s.value)).map((s) => s.label).join(", "),
            remaining: picked.map((s) => s.label).join(", "),
          })}
        </p>
      ) : null}
      {choices.state === "failed" ? <ActionError message={readFailure(m, choices.error)} onRetry={choices.retry} /> : null}
      {ready ? <KeyValueList items={subjectOnly ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : additionItems(m, additions)} /> : null}
    </FormDialog>
  )
}

/** What the additions add, each once: the Target as a subject, and each rig the Project lacks. */
function additionItems(m: Messages, additions: readonly ProjectAddition[]) {
  const rigs = [...new Map(additions.flatMap((a) => (a.addedRig ? [[a.addedRig.id, a.addedRig.name] as const] : []))).values()]
  return [
    ...(additions.some((a) => a.addsSubject) ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : []),
    ...rigs.map((name) => ({ label: m.home_adds(), value: m.session_adds_rig({ name }) })),
  ]
}

/** The coverage read the dialog takes its sessions from. */
export interface CoverageRead {
  data?: TargetCoverage | null
  error: unknown
  isSuccess: boolean
  refetch: () => Promise<unknown>
}

type SessionChoices =
  | { state: "reading" }
  | { state: "failed"; error: unknown; retry: () => void }
  | { state: "ready"; options: { value: string; label: string; disabled: boolean }[] }

/**
 * The coverage's sessions, each named as Library names it (night, channel,
 * exposure and framing from its capture key, `library_session`), and an
 * offline-only one shown disabled with "Offline". Reading until every read
 * settles; a failed read is `failed` with its retry, never an empty list.
 */
function useSessionChoices(m: Messages, coverage: CoverageRead, open: boolean): SessionChoices {
  const listed = coverageSessions(coverage.data)
  const reads = useQueries({ queries: listed.map((s) => ({ ...libraryQuery("librarySession", s.sessionId), enabled: open })) })
  if (coverage.error) return { state: "failed", error: coverage.error, retry: () => void coverage.refetch() }
  if (!coverage.isSuccess) return { state: "reading" }
  const failed = reads.filter((r) => r.error)
  if (failed.length > 0) return { state: "failed", error: failed[0]!.error, retry: () => failed.forEach((r) => void r.refetch()) }
  if (reads.some((r) => !r.data)) return { state: "reading" }
  const seen = new Map<string, number>()
  const options = listed.map((s, i) => {
    const name = sessionLabel(m, reads[i]!.data!.detail.summary.session)
    // Two sessions the key names alike (night, channel, exposure, framing) stay apart by their order.
    const n = (seen.get(name) ?? 0) + 1
    seen.set(name, n)
    const unique = n > 1 ? `${name} (${n})` : name
    return { value: s.sessionId, label: s.available ? unique : `${unique} · ${m.status_offline()}`, disabled: !s.available }
  })
  return { state: "ready", options }
}
