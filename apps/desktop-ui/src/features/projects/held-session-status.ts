/**
 * What a held session's row says about its inputs now (J25 S2/S2a, J22 S15a,
 * VSEL-FR-09/12): availability, review readiness, and what the Library's
 * Target association says against the Target the session joined on. A
 * regroup, a changed Target or an offline original is shown here, never
 * applied as a removal. Captures with no copy available now are counted as
 * last observed, never as verified.
 */
import type { AssociationState, Availability, ProjectCapture_Serialize, ProjectSessionMember, SessionAdmission_Serialize, SessionDetail_Serialize, SessionReadiness } from "@/api/ipc"

/** The step intake still needs, as admission names it; `ready` when no blocker names one. shortcut: mirrors features/library/words.ts admissionReadiness, which this feature may not import; share it when a common home exists. */
function readinessOf(admission: SessionAdmission_Serialize): SessionReadiness {
  for (const blocker of admission.blockers) if (blocker.blocker === "not_ready") return blocker.readiness
  return "ready"
}

export interface HeldStatus {
  availability: Availability
  /** The session's own last recorded observation. */
  lastObservedAt: string | null
  readiness: SessionReadiness
  unreviewed: number
  changed: number
  /** Held captures with no copy available now: counted from the last observation only. */
  lastObserved: number
  /** The Library's Target association, null when it has none. */
  targetState: AssociationState | null
  /** The Library now confirms a different Target than the one the session joined on. */
  targetChanged: boolean
  agrees: number
  conflicts: number
  /** A regroup replaced the session or moved its grouping on. */
  regrouped: boolean
}

export function heldStatus(member: ProjectSessionMember, captures: readonly ProjectCapture_Serialize[], detail: SessionDetail_Serialize, admission: SessionAdmission_Serialize): HeldStatus {
  const available = new Set(detail.assets.filter((a) => a.availability === "available").map((a) => a.id))
  const target = detail.associations.find((a) => a.kind === "target") ?? null
  const evidence = target?.evidence ?? []
  return {
    availability: detail.summary.availability,
    lastObservedAt: detail.summary.lastObservedAt,
    readiness: readinessOf(admission),
    unreviewed: admission.intake.unreviewedFrames,
    changed: admission.intake.changedFrames,
    lastObserved: captures.filter((c) => !c.copies.some((copy) => available.has(copy.assetId))).length,
    targetState: target?.state ?? null,
    targetChanged: target?.state === "confirmed" && target.subjectId !== null && target.subjectId !== member.targetId,
    agrees: evidence.filter((e) => e.kind === "alias" && e.agrees).length,
    conflicts: evidence.filter((e) => e.kind === "conflict" || (e.kind === "alias" && !e.agrees)).length,
    regrouped: admission.intake.superseded || admission.intake.groupingRevision !== member.groupingRevision,
  }
}
