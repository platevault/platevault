/**
 * Add to Project from a Target page (J20 S1, PRJ-FR-19): the user picks an
 * open Project and one of this Target's sessions, the library says what the
 * addition adds (`project_preview_session_addition`), and Add commits
 * exactly that addition at the revisions the preview read
 * (`project_add_session`). A stale Project or session is refused as
 * `conflict`: every library read refreshes, the dialog stays open with the
 * choice, and the preview reads again.
 *
 * Features never import each other (I6), so this is the Targets area's own
 * dialog over the same commands Library's session Add to Project uses.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { type ActionResult, library, type ProjectSummary, type TargetCoverage } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { SelectField } from "@/components/app/fields"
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

/** Run the addition and, on success or `conflict`, refresh every library read: the Target's row, Projects and the preview. */
async function projectWrite<T>(client: ReturnType<typeof useQueryClient>, write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> {
  const result = await write()
  const conflict = !result.ok && result.failure.source === "library" && result.failure.error.code === "conflict"
  if (result.ok || conflict) await client.invalidateQueries({ queryKey: ["library"] })
  return result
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
  const { values, set } = useDialogForm(open, () => ({ projectId: "", sessionId: "" }))
  const projectId = values.projectId || projects[0]?.id || ""
  const choices = useSessionChoices(m, coverage, open)
  const sessions = choices.state === "ready" ? choices.options : []
  const offered = sessions.filter((s) => !s.disabled)
  const picked = offered.find((s) => s.value === values.sessionId)
  const sessionId = picked?.value ?? offered[0]?.value ?? ""
  const preview = useQuery({ ...libraryQuery("projectPreviewSessionAddition", sessionId, projectId), enabled: open && projectId !== "" && sessionId !== "" })
  const addition = preview.data
  const project = projects.find((p) => p.id === projectId)
  const session = sessions.find((s) => s.value === sessionId)
  const label = m.session_add_session()
  const reason =
    choices.state === "failed"
      ? readFailure(m, choices.error)
      : choices.state === "reading"
        ? m.home_reading()
        : sessions.length === 0
          ? m.target_no_sessions()
          : offered.length === 0
            ? m.target_no_available_session()
            : preview.error
              ? readFailure(m, preview.error)
              : m.home_reading()
  const unavailable = !addition || !session ? { action: m.actions_blocked({ action: label }), reason, blockers: [] } : undefined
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
          if (!addition || !project) return
          const result = await projectWrite(client, () => library.projectAddSession(addition.session, addition.projectId, addition.projectRevision))
          if (result.ok) toast({ message: m.session_added_to_project({ session: session?.label ?? "", project: project.name }) })
          return result
        },
      }}
    >
      <SelectField label={m.nav_projects()} value={projectId} options={projects.map((p) => ({ value: p.id, label: p.name }))} onChange={(next) => set({ projectId: next })} />
      <SelectField label={m.nav_sessions()} value={sessionId} options={sessions} onChange={(next) => set({ sessionId: next })} />
      {choices.state === "failed" ? <ActionError message={reason} onRetry={choices.retry} /> : null}
      {addition ? (
        <KeyValueList
          items={[
            ...(addition.addsSubject ? [{ label: m.home_adds(), value: m.home_adds_target_subject() }] : []),
            ...(addition.addedRig ? [{ label: m.home_adds(), value: m.session_adds_rig({ name: addition.addedRig.name }) }] : []),
          ]}
        />
      ) : null}
    </FormDialog>
  )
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
