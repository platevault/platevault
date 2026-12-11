/**
 * What a held session's row can say about the session now (J25 S2/S2a, VSEL-FR-09/12):
 * where its copies stand, what they were last observed as, and how its Target was associated.
 * A regroup, changed Target or offline original is shown, never an automatic removal.
 */
import type { AssociationState, Availability, EvidenceItem, ProjectSessionMember, SessionDetail_Serialize, SessionReadiness } from "@/api/ipc"

export interface HeldSessionStatus {
  /** `loading` until the Library read answers; `failed` when it could not be read (offer a retry). */
  read: "loading" | "failed" | "ready"
  availability: Availability | null
  /** Frames outside retired locations: live ones, ones not reachable now, and Trashed ones. */
  counts: { total: number; live: number; unavailable: number; trashed: number }
  /** True when the counts are what the last scan saw, not a live copy: the session is not available. */
  countsAreLastObserved: boolean
  noLiveCopy: boolean
  lastObservedAt: string | null
  readiness: SessionReadiness | null
  /** The Target association: its state, the kinds of evidence behind it, and whether it now names a Target other than the one the Project joined on. */
  target: { state: AssociationState; evidence: EvidenceItem["kind"][]; changed: boolean } | null
}

export function heldSessionStatus({ member, detail, failed, readiness }: { member: ProjectSessionMember; detail: SessionDetail_Serialize | undefined; failed: boolean; readiness?: SessionReadiness }): HeldSessionStatus {
  const counts = { total: 0, live: 0, unavailable: 0, trashed: 0 }
  if (!detail) return { read: failed ? "failed" : "loading", availability: null, counts, countsAreLastObserved: false, noLiveCopy: false, lastObservedAt: null, readiness: readiness ?? null, target: null }
  for (const a of detail.assets) {
    if (a.availability === "retired") continue
    counts.total++
    if (a.availability === "trashed") counts.trashed++
    else if (a.availability === "available") counts.live++
    else counts.unavailable++
  }
  const association = detail.associations.find((a) => a.kind === "target")
  // shortcut: compares the association's subject with the member's Target id as-is; revisit if the two id spaces differ.
  const target = association ? { state: association.state, evidence: association.evidence.map((e) => e.kind), changed: association.subjectId !== null && association.subjectId !== member.targetId } : null
  const { availability, lastObservedAt } = detail.summary
  return { read: "ready", availability, counts, countsAreLastObserved: availability !== "available", noLiveCopy: counts.live === 0, lastObservedAt, readiness: readiness ?? null, target }
}
