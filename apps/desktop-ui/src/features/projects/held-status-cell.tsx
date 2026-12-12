/**
 * The Status cell of a held session's row (J25 S2/S2a, J22 S15a): what
 * `held-session-status.ts` reads, as labels and values. A failed read says so
 * and retries; it is never shown as a clean session.
 */
import { useQuery } from "@tanstack/react-query"
import type { ProjectCapture_Serialize, ProjectSessionMember } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionError } from "@/components/app/feedback"
import { ReadinessBadge } from "@/components/domain/readiness-badge"
import { formatCount, formatDateTime } from "@/lib/format"
import { heldStatus } from "./held-session-status"
import { availabilityBadge } from "./session-picker"

export function HeldStatusCell({ member, captures }: { member: ProjectSessionMember; captures: readonly ProjectCapture_Serialize[] }) {
  const m = useMessages()
  const session = useQuery(libraryQuery("librarySession", member.sessionId))
  const admission = useQuery(libraryQuery("pixSessionIntake", member.sessionId))
  const detail = session.data?.detail
  if (session.error || admission.error) {
    return (
      <ActionError
        message={m.project_held_status_unavailable()}
        onRetry={() => {
          void session.refetch()
          void admission.refetch()
        }}
      />
    )
  }
  if (!detail || !admission.data) return <span aria-busy="true">{m.common_loading()}</span>
  const s = heldStatus(member, captures, detail, admission.data)
  const lines = [
    s.lastObserved > 0 ? `${m.project_held_last_observed({ count: formatCount(s.lastObserved) })}${s.lastObservedAt ? ` · ${formatDateTime(s.lastObservedAt)}` : ""}` : null,
    s.targetChanged ? m.project_held_target_changed() : null,
    s.agrees + s.conflicts > 0 ? m.project_held_evidence({ agrees: formatCount(s.agrees), conflicts: formatCount(s.conflicts) }) : null,
    s.regrouped ? m.project_held_regrouped() : null,
  ].filter((l): l is string => l !== null)
  return (
    <>
      {availabilityBadge(s.availability)} <ReadinessBadge readiness={s.readiness} unreviewed={s.unreviewed + s.changed} trashed={false} />
      {lines.map((line) => (
        <span key={line}>
          <br />
          <small>{line}</small>
        </span>
      ))}
    </>
  )
}
