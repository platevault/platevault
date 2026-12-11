/** A held session's status lines: readiness, Target association evidence, and last-observed counts (J25 S2/S2a). Mounted in the Held row by the Sessions tab. */
import { useMessages } from "@/app/preferences"
import { ReadinessBadge } from "@/components/domain/readiness-badge"
import { ActionError } from "@/components/app/feedback"
import { StatusBadge } from "@/components/app/status"
import { formatCount, formatDate } from "@/lib/format"
import type { HeldSessionStatus } from "./held-session-status"

export function HeldSessionStatusLines({ status, onRetry }: { status: HeldSessionStatus; onRetry?: () => void }) {
  const m = useMessages()
  if (status.read === "loading") return <small>{m.common_loading()}</small>
  if (status.read === "failed") return <ActionError message={m.held_status_read_failed()} onRetry={onRetry} />
  const evidence = status.target?.evidence.map((kind) => m[`held_status_evidence_${kind}`]()).join(", ")
  return (
    <>
      {status.readiness ? <ReadinessBadge readiness={status.readiness} unreviewed={0} trashed={false} /> : null}
      {status.noLiveCopy ? <StatusBadge kind="availability" value="offline" label={m.held_status_no_live_copy()} /> : null}
      {status.countsAreLastObserved && status.lastObservedAt ? (
        <small>{m.held_status_last_observed({ live: formatCount(status.counts.live), total: formatCount(status.counts.total), date: formatDate(status.lastObservedAt) })}</small>
      ) : null}
      {status.target ? (
        <small>
          {status.target.changed ? `${m.held_status_target_changed()}. ` : ""}
          {evidence}
        </small>
      ) : null}
    </>
  )
}
