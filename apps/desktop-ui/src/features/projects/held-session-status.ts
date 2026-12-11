/**
 * What a held session's row can say about the session now (J25 S2/S2a, VSEL-FR-09/12):
 * where its copies stand, what they were last observed as, and how its Target was associated.
 * A regroup, changed Target or offline original is shown, never an automatic removal.
 */
import type { Asset_Serialize, AssociationState, Availability, EvidenceItem, ProjectSessionMember, SessionDetail_Serialize, SessionReadiness } from "@/api/ipc"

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
  /**
   * The Target association: its state, the evidence as the scan recorded it, whether it counts as confirmed
   * (mirrors `counts_as_confirmed`), and whether a confirmed association now names a Target other than the
   * one the Project joined on, with that Target's id and, when the caller knows it, its name.
   */
  target: { state: AssociationState; confirmed: boolean; items: EvidenceItem[]; evidence: EvidenceItem["kind"][]; changed: boolean; subjectId: string | null; subjectName: string | null } | null
}

/** Mirrors `counts_as_confirmed` in platevault-model: confirmed, or Suggested with an agreeing alias, qualified geometry and no conflict. */
function countsAsConfirmed(state: AssociationState, evidence: EvidenceItem[]): boolean {
  if (state === "confirmed") return true
  if (state !== "suggested") return false
  const alias = evidence.some((e) => e.kind === "alias" && e.agrees)
  const geometry = evidence.some((e) => (e.kind === "coordinates" || e.kind === "footprint") && e.qualified)
  return alias && geometry && !evidence.some((e) => e.kind === "conflict")
}

export function heldSessionStatus({ member, detail, failed, readiness, targetName }: { member: ProjectSessionMember; detail: SessionDetail_Serialize | undefined; failed: boolean; readiness?: SessionReadiness; targetName?: string }): HeldSessionStatus {
  const counts = { total: 0, live: 0, unavailable: 0, trashed: 0 }
  if (!detail) return { read: failed ? "failed" : "loading", availability: null, counts, countsAreLastObserved: false, noLiveCopy: false, lastObservedAt: null, readiness: readiness ?? null, target: null }
  // One capture per logical frame (D16): mirrored copies count once. Live when any copy is available.
  const byId = new Map(detail.assets.map((a) => [a.id, a]))
  const groups: Asset_Serialize[][] = detail.members.map((m) => m.copies.flatMap((id) => byId.get(id) ?? []))
  const grouped = new Set(detail.members.flatMap((m) => m.copies))
  for (const a of detail.assets) if (!grouped.has(a.id)) groups.push([a])
  for (const copies of groups) {
    const kept = copies.filter((a) => a.availability !== "retired")
    if (kept.length === 0) continue
    counts.total++
    if (kept.some((a) => a.availability === "available")) counts.live++
    else if (kept.every((a) => a.availability === "trashed")) counts.trashed++
    else counts.unavailable++
  }
  const association = detail.associations.find((a) => a.kind === "target")
  const confirmed = association ? countsAsConfirmed(association.state, association.evidence) : false
  const changed = !!association && confirmed && association.subjectId !== null && association.subjectId !== member.targetId
  const target = association ? { state: association.state, confirmed, items: association.evidence, evidence: association.evidence.map((e) => e.kind), changed, subjectId: association.subjectId, subjectName: changed ? (targetName ?? null) : null } : null
  const { availability, lastObservedAt } = detail.summary
  return { read: "ready", availability, counts, countsAreLastObserved: availability !== "available", noLiveCopy: counts.live === 0, lastObservedAt, readiness: readiness ?? null, target }
}
