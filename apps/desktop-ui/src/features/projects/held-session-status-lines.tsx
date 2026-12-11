/** A held session's status lines: readiness, Target association evidence, and last-observed counts (J25 S2/S2a). Mounted in the Held row by the Sessions tab. */
import { useMessages } from "@/app/preferences"
import { ReadinessBadge } from "@/components/domain/readiness-badge"
import { ActionError } from "@/components/app/feedback"
import { StatusBadge } from "@/components/app/status"
import { formatCount, formatDate } from "@/lib/format"
import type { EvidenceItem } from "@/api/ipc"
import type { HeldSessionStatus } from "./held-session-status"

export function HeldSessionStatusLines({ status, onRetry }: { status: HeldSessionStatus; onRetry?: () => void }) {
  const m = useMessages()
  if (status.read === "loading") return <small>{m.common_loading()}</small>
  if (status.read === "failed") return <ActionError message={m.held_status_read_failed()} onRetry={onRetry} />
  const evidenceText = (e: EvidenceItem) =>
    e.kind === "alias"
      ? (e.agrees ? m.held_status_alias_agrees : m.held_status_alias_disagrees)({ name: e.normalized })
      : e.kind === "header"
        ? m.held_status_evidence_header_value({ field: e.field, value: e.value })
        : e.kind === "conflict"
          ? m.held_status_evidence_conflict_values({ field: e.field, values: e.values.join(", ") })
          : m[`held_status_evidence_${e.kind}`]()
  const evidence = status.target?.items.map(evidenceText).join(", ")
  return (
    <>
      {status.readiness ? <ReadinessBadge readiness={status.readiness} unreviewed={0} trashed={false} /> : null}
      {status.noLiveCopy ? <StatusBadge kind="availability" value="offline" label={m.held_status_no_live_copy()} /> : null}
      {status.countsAreLastObserved ? (
        <small>
          {status.lastObservedAt
            ? m.held_status_last_observed({ live: formatCount(status.counts.live), total: formatCount(status.counts.total), date: formatDate(status.lastObservedAt) })
            : m.held_status_last_observed_undated({ live: formatCount(status.counts.live), total: formatCount(status.counts.total) })}
        </small>
      ) : null}
      {status.target ? (
        <small>
          {status.target.changed ? `${status.target.subjectName ? m.held_status_target_changed_to({ name: status.target.subjectName }) : status.target.subjectId ? m.held_status_target_changed_to_id({ id: status.target.subjectId }) : m.held_status_target_changed()}. ` : ""}
          {status.target.confirmed ? "" : `${(status.target.state === "unresolved" ? m.held_status_target_unresolved : status.target.state === "needs_review" ? m.held_status_target_needs_review : m.held_status_target_suggested)()}. `}
          {evidence}
        </small>
      ) : null}
    </>
  )
}
