/**
 * The Status cell of a held session's row (J25 S2/S2a, J22 S15a): what
 * `held-session-status.ts` reads, as labels and values. A failed read says so
 * and retries; it is never shown as a clean session.
 */
import { useQuery } from "@tanstack/react-query"
import type { EvidenceItem, ProjectCapture_Serialize, ProjectSessionMember } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionError } from "@/components/app/feedback"
import { ReadinessBadge } from "@/components/domain/readiness-badge"
import { formatCount, formatDateTime } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { heldStatus } from "./held-session-status"
import { availabilityBadge } from "./session-picker"

/** One evidence item in the Library's words. shortcut: mirrors features/library/session-intake.tsx evidenceText, which this feature may not import; share it when a common home exists. */
function evidenceWord(m: Messages, e: EvidenceItem): string {
  switch (e.kind) {
    case "alias":
      return e.agrees ? m.session_evidence_alias_agrees({ alias: e.normalized }) : m.session_evidence_alias({ alias: e.normalized })
    case "coordinates":
    case "footprint":
      return e.qualified ? m.session_evidence_pointing() : m.session_evidence_pointing_unqualified()
    case "coverage":
      return e.part ? m.session_evidence_coverage_part({ cover: `${Math.round((e.cover ?? 0) * 100)}%` }) : m.session_evidence_coverage_whole({ fill: `${Math.round((e.fill ?? 0) * 100)}%` })
    case "header":
      return `${e.field}: ${e.value}`
    case "unknown":
      return m.session_evidence_unknown({ field: e.field })
    case "conflict":
      return m.session_evidence_conflict({ field: e.field })
  }
}

export function HeldStatusCell({ member, captures }: { member: ProjectSessionMember; captures: readonly ProjectCapture_Serialize[] }) {
  const m = useMessages()
  const session = useQuery(libraryQuery("librarySession", member.sessionId))
  const admission = useQuery(libraryQuery("pixSessionIntake", member.sessionId))
  const detail = session.data?.detail
  const s = detail && admission.data ? heldStatus(member, captures, detail, admission.data) : null
  const newTarget = useQuery({ ...libraryQuery("targetsGet", s?.newTargetId ?? "", null), enabled: s?.newTargetId != null })
  if (session.error || admission.error || newTarget.error) {
    return (
      <ActionError
        message={m.project_held_status_unavailable()}
        onRetry={() => {
          if (session.error) void session.refetch()
          if (admission.error) void admission.refetch()
          if (newTarget.error) void newTarget.refetch()
        }}
      />
    )
  }
  if (!s) return <span aria-busy="true">{m.common_loading()}</span>
  const lines = [
    s.lastObserved > 0 ? `${m.project_held_last_observed({ count: formatCount(s.lastObserved) })}${s.lastObservedAt ? ` · ${formatDateTime(s.lastObservedAt)}` : ""}` : null,
    s.newTargetId ? m.project_held_target_changed({ target: newTarget.data?.row.target.designation ?? "…" }) : null,
    ...s.evidence.map((e) => evidenceWord(m, e)),
    s.regrouped ? m.project_held_regrouped() : null,
  ].filter((l): l is string => l !== null)
  return (
    <>
      {availabilityBadge(s.availability)} <ReadinessBadge readiness={s.readiness} unreviewed={s.unreviewed + s.changed} trashed={false} />
      {lines.map((line, i) => (
        <span key={i}>
          <br />
          <small>{line}</small>
        </span>
      ))}
    </>
  )
}
