/**
 * The Project's pending changes (066 VSEL-FR-12, VSEL-FR-16; J25 S4): each
 * change with its source, on the Sessions step and the View step from one
 * read. Before the read finishes, or when it fails, the list says so with
 * Retry; it never reads as "No pending changes".
 *
 * Every change of the Project's own offers Discard (`project_discard_change`
 * restores it from the View's basis at the read revision). A calibration
 * change came from the session's calibration and a rejection from the
 * Library: neither offers Discard, and each offers Remove session from
 * Project, which drops the membership and leaves the Library's marks and the
 * calibration as they are. Other Library changes offer none: they are
 * resolved in the Library.
 */
import { type QueryClient, useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { Trash2, Undo2 } from "lucide-react"
import { failureOf, library, type PendingChange_Serialize, type ProjectDesired_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { BoxTable } from "@/components/app/box"
import type { Column, MenuItem } from "@/components/app/contracts"
import { ActionError, TableSkeleton } from "@/components/app/feedback"
import { readFailureMessage } from "@/components/app/run-result"
import type { DetailSection } from "@/components/templates/detail-page"
import type { Messages } from "@/lib/i18n"
import { changeSession, changeSource, changeText, includedFrames, pendingGroupName, sourceText } from "./apply-words"
import { inputsQuery, isLocked, type ProjectHeader, projectWrite } from "./queries"

interface PendingRow {
  id: string
  change: string
  source: string
  sessionId: string | null
  undo: MenuItem[]
}

/** How a pending change is taken back before Apply (J25 S4, D-W109). */
export function pendingUndo(m: Messages, client: QueryClient, projectName: string, desired: ProjectDesired_Serialize, change: PendingChange_Serialize): MenuItem[] {
  const { projectId, revision } = desired
  if (changeSource(change) === "project") {
    return [{ id: "discard", label: m.project_discard(), icon: Undo2, run: () => projectWrite(client, () => library.projectDiscardChange(projectId, revision, change)) }]
  }
  switch (change.change) {
    case "calibration_changed":
    case "library_rejected":
      return [
        {
          id: "remove-session",
          label: m.project_remove_session(),
          icon: Trash2,
          kind: "destructive",
          confirm: { title: m.project_remove_sessions_title({ count: 1, project: projectName }), confirm: { label: m.project_remove(), kind: "destructive" } },
          run: () => projectWrite(client, () => library.projectRemoveSessions(projectId, revision, [change.sessionId])),
        },
      ]
    default:
      return []
  }
}

/** The Pending changes section for a Project's step: its count appears only once the list is read. */
export function usePendingSection(header: ProjectHeader): DetailSection {
  const m = useMessages()
  const inputs = useQuery(inputsQuery(header.id))
  return {
    id: "pending",
    title: m.project_pending_changes(),
    count: inputs.error ? undefined : inputs.data?.pending.length,
    flush: true,
    content: <PendingPanel header={header} />,
  }
}

function PendingPanel({ header }: { header: ProjectHeader }) {
  const m = useMessages()
  const client = useQueryClient()
  const navigate = useNavigate()
  const inputs = useQuery(inputsQuery(header.id))
  const locked = isLocked(header.lifecycle)
  const desired = inputs.data?.desired
  const pending = inputs.data?.pending ?? []
  const sessions = useSessionSummaries(pending.flatMap((c) => changeSession(c) ?? []))
  const groupName = pendingGroupName(m, desired?.groups ?? [], pending)
  const failure = inputs.error ? failureOf(inputs.error) : null
  const error = inputs.error ? <ActionError className="p-3" message={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void inputs.refetch()} /> : null
  // A failed read, first or later, shows only the failure with Retry: the last list and its count are not shown as current.
  if (error || !inputs.data || !desired) return error ?? <TableSkeleton rows={2} columns={2} label={m.common_loading()} />
  const frames = includedFrames(desired.captures)
  const rows: PendingRow[] = pending.map((change, i) => ({
    id: String(i),
    change: changeText(m, change, (id) => labelOf(m, sessions, id), groupName, frames),
    source: sourceText(m, changeSource(change)),
    sessionId: changeSession(change),
    undo: locked ? [] : pendingUndo(m, client, header.name, desired, change),
  }))
  const open = (r: PendingRow) => (r.sessionId ? void navigate({ to: "/sessions/$sessionId", params: { sessionId: r.sessionId } }) : undefined)
  const columns: Column<PendingRow>[] = [
    { id: "change", header: m.dialog_changes(), cell: (r) => r.change, sortValue: (r) => r.change, rowHeader: true, truncate: true },
    { id: "source", header: m.project_change_source(), cell: (r) => r.source, sortValue: (r) => r.source },
  ]
  return (
    <BoxTable
      label={m.project_pending_changes_of({ name: header.name })}
      rows={rows}
      columns={columns}
      getRowId={(r) => r.id}
      rowLabel={(r) => r.change}
      rowActions={(r) => [...(r.sessionId ? [{ id: "open-session", label: m.project_open_session(), run: () => open(r) }] : []), ...r.undo]}
      empty={m.project_no_pending_changes()}
    />
  )
}
