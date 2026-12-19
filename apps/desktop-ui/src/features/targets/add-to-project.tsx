/**
 * Add to Project from a Target page (J20 S1, PRJ-FR-19): the user picks an
 * open Project and any of this Target's sessions (Select all picks every
 * available one), the library says what each addition adds
 * (`project_preview_session_addition`), and Add commits exactly those
 * additions in one `project_add_sessions` call, all or none, at the Project
 * revision and each session's decision revision its preview row carried.
 *
 * The selection is the model's (`add-selection`): the set of sessions the
 * user chose, which no read and no change of Project narrows or widens. A
 * chosen session that is no longer available (offline, gone from the
 * coverage, its preview on another Target) stays chosen and marked, and
 * blocks Add and Retry until the user changes the selection. Previews that
 * carry different Project revisions are read again once per mismatch, with
 * Refresh after that. A stale Project or session is refused as `conflict`
 * with nothing written: every library read refreshes, and Retry sends the
 * chosen set at the revisions of the refreshed previews.
 *
 * With no session chosen, Add subject adds the Target alone as a Project
 * subject (`project_set_subjects`), and no session joins the Project.
 *
 * Features never import each other (I6), so this is the Targets area's own
 * dialog over the same commands Library's session Add to Project uses.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useEffect, useRef } from "react"
import { type ActionResult, library, type ProjectAddition, type ProjectDesired, type ProjectSummary, type TargetCoverage } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { ChoiceListField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { ActionError, toast } from "@/components/app/feedback"
import { type SelectionRead, useAddModel, useAddState } from "@/components/domain/add-selection"
import { sessionLabel } from "@/components/domain/session-label"
import type { Messages } from "@/lib/i18n"
import { coverageSessions } from "./coverage"
import { readFailure } from "./parts"

/** Every Project by name, Closed ones left out by the library: what Add to Project offers once Open. */
export const openProjectsQuery = () => libraryQuery("projectList", null, false, 0, 1000)

/** The Projects Add to Project can add to. */
export const openProjects = (projects: readonly ProjectSummary[] | null | undefined) => (projects ?? []).filter((p) => p.lifecycle === "open")

/**
 * Commit the previewed additions in one call, each session on this page's
 * Target at the decision revision its preview carried, and nothing when any
 * is refused. Then, on success or a `conflict`, refresh every library read:
 * the Target's row, Projects and the previews.
 */
async function addAll(
  client: ReturnType<typeof useQueryClient>,
  targetId: string,
  [first, ...rest]: readonly [ProjectAddition, ...ProjectAddition[]],
): Promise<ActionResult<ProjectDesired>> {
  const result = await library.projectAddSessions(
    first.projectId,
    first.projectRevision,
    [first, ...rest].map((a) => ({ sessionId: a.session.sessionId, expected: null, decisionRevision: a.session.decisionRevision, targetId })),
    null,
  )
  const conflict = !result.ok && result.failure.source === "library" && (result.failure.error.code === "conflict" || result.failure.error.code === "source_unavailable")
  if (result.ok || conflict) await client.invalidateQueries({ queryKey: ["library"] })
  return result
}

const previewQuery = (sessionId: string, projectId: string) => libraryQuery("projectPreviewSessionAddition", sessionId, projectId)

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
  const { values, set } = useDialogForm<{ projectId: string }>(open, () => ({ projectId: "" }))
  const projectId = values.projectId || projects[0]?.id || ""
  const project = projects.find((p) => p.id === projectId)
  // The chosen sessions, each with the name it had when chosen, are the model's: a chosen session that leaves the coverage stays listed by it.
  const { model, dispatch } = useAddModel(open)
  // Any change of Project, chosen or the default moving, keeps the selection and re-arms its re-read.
  useEffect(() => dispatch({ type: "destination" }), [projectId, dispatch])
  const choices = useSessionChoices(m, coverage, open)
  const sessions = choices.state === "ready" ? choices.options : []
  const chosenIds = model.chosen.map((c) => c.id)
  const listed = new Map(sessions.map((s) => [s.value, s]))
  // Only a listed, available session is previewed; any other chosen one is unavailable without a read.
  const previewed = chosenIds.filter((id) => listed.get(id)?.disabled === false)
  const previews = useQueries({ queries: previewed.map((id) => ({ ...previewQuery(id, projectId), enabled: open && projectId !== "" })) })
  const previewOf = new Map(previewed.map((id, i) => [id, previews[i]!]))
  const targetId = coverage.data?.targetId
  const readOf = (id: string): SelectionRead => {
    if (choices.state === "failed") return "failed"
    if (choices.state !== "ready" || targetId === undefined) return "reading"
    const preview = previewOf.get(id)
    if (!preview) return { available: false, revision: 0 }
    // A failed re-read keeps its old data: never count it as read.
    if (preview.isFetching) return "reading"
    if (preview.error) return "failed"
    if (!preview.data) return "reading"
    return { available: preview.data.targetId === targetId, revision: preview.data.projectRevision }
  }
  const rereadAll = () => previewed.forEach((id) => void client.refetchQueries({ queryKey: previewQuery(id, projectId).queryKey }))
  const { state, latest } = useAddState(model, dispatch, { destination: project !== undefined && targetId !== undefined, readOf }, rereadAll)
  const subjectOnly = state.state === "selecting"
  const record = useQuery({ ...libraryQuery("projectGet", projectId), enabled: open && projectId !== "" && subjectOnly })
  const isSubject = record.data?.subjects.some((s) => s.targetId === targetId) ?? false
  const previewError = previews.find((p) => p.error)?.error
  // A preview on another Target means a session moved since coverage was read: refresh the coverage, the selection stays.
  const moved = targetId !== undefined && previews.some((p) => p.data && p.data.targetId !== targetId)
  useEffect(() => {
    if (moved) void client.invalidateQueries({ queryKey: ["library"] })
  }, [moved, client])
  const unavailableIds = new Set(state.state === "blocked" && state.reason === "unavailable" ? state.ids : [])
  const ready = subjectOnly ? !!record.data && !!targetId && !isSubject && !!project : state.state === "ready"
  const busy = state.state === "submitting" || state.state === "done"
  // What the submit checks again when it starts: the latest render's reads and destination, never the ones of the render it came from.
  const now = useRef({ project, targetId, previewOf, chosen: model.chosen, record: record.data })
  now.current = { project, targetId, previewOf, chosen: model.chosen, record: record.data }
  const count = chosenIds.length
  const label = subjectOnly ? m.store_label_add_subject() : count > 1 ? m.target_add_sessions({ count }) : m.session_add_session()
  const offered = sessions.filter((s) => !s.disabled)
  const offlineOnly = [...unavailableIds].every((id) => listed.get(id)?.disabled === true)
  const reason =
    choices.state === "failed"
      ? readFailure(m, choices.error)
      : choices.state === "reading"
        ? m.home_reading()
        : !project
          ? m.target_no_open_project()
          : unavailableIds.size > 0
            ? offlineOnly
              ? m.target_no_available_session()
              : m.target_session_moved()
            : sessions.length === 0
              ? m.target_no_sessions()
              : offered.length === 0 && subjectOnly
                ? m.target_no_available_session()
                : subjectOnly
                  ? record.error
                    ? readFailure(m, record.error)
                    : isSubject
                      ? m.target_select_session()
                      : m.home_reading()
                  : previewError
                    ? readFailure(m, previewError)
                    : m.home_reading()
  const unavailable = !ready && !busy ? { action: m.actions_blocked({ action: label }), reason, blockers: [] } : undefined
  // Every chosen session stays a row the user can clear; an unavailable one is marked.
  const marked = (id: string, name: string) => (unavailableIds.has(id) && listed.get(id)?.disabled !== true ? `${name} · ${m.coverage_unavailable()}` : name)
  const options = [
    ...sessions.map((s) => (chosenIds.includes(s.value) ? { ...s, label: marked(s.value, s.label), disabled: false } : s)),
    ...model.chosen.filter((c) => !listed.has(c.id)).map((c) => ({ value: c.id, label: marked(c.id, c.label), disabled: false })),
  ]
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
          const { project, targetId, previewOf, chosen, record } = now.current
          if (!project || targetId === undefined) return
          if (latest.current.state === "selecting") {
            if (!record || record.subjects.some((s) => s.targetId === targetId)) return
            const subjects = [...record.subjects.map((s) => ({ targetId: s.targetId, name: s.name })), { targetId }]
            const done = await library.projectSetSubjects(project.id, record.revision, subjects)
            await client.invalidateQueries({ queryKey: ["library"] })
            if (done.ok) toast({ message: m.target_subject_added({ project: project.name }) })
            return done
          }
          // Submit only from Ready, checked again here on the latest reads: every chosen session available at one revision, the Project and Target present.
          if (latest.current.state !== "ready") return
          const [first, ...rest] = chosen.map((c) => previewOf.get(c.id)!.data!)
          if (!first) return
          dispatch({ type: "submit" })
          const result = await addAll(client, targetId, [first, ...rest])
          dispatch({ type: "submitted", ok: result.ok })
          if (result.ok) {
            toast({
              message: chosen.length > 1 ? m.sessions_added_to_project({ count: chosen.length, project: project.name }) : m.session_added_to_project({ session: chosen[0]?.label ?? "", project: project.name }),
            })
          }
          return result
        },
      }}
    >
      <SelectField
        label={m.nav_projects()}
        value={projectId}
        options={projects.map((p) => ({ value: p.id, label: p.name }))}
        onChange={(next) => {
          // Another Project keeps the chosen sessions: their previews read again for it.
          set({ projectId: next })
        }}
      />
      <ChoiceListField
        label={m.nav_sessions()}
        value={chosenIds}
        options={options}
        selectAll={m.menu_select_all()}
        onChange={(next) => dispatch({ type: "choose", chosen: next.map((id) => ({ id, label: model.chosen.find((c) => c.id === id)?.label ?? listed.get(id)?.label ?? id })) })}
      />
      {choices.state === "failed" ? <ActionError message={readFailure(m, choices.error)} onRetry={choices.retry} /> : null}
      {state.state === "blocked" && (state.reason === "mixed" || state.reason === "failed") ? <ActionButton action={{ id: "refresh-previews", label: m.target_refresh_previews(), run: rereadAll }} /> : null}
      {ready ? <KeyValueList items={subjectOnly ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : additionItems(m, chosenIds.map((id) => previewOf.get(id)!.data!))} /> : null}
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
