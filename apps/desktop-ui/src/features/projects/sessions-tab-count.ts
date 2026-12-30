/**
 * One session's frame count on the Sessions step (J22 S10/S11, VSEL-FR-15).
 *
 * Each held light gets one decision, the same one the next build makes
 * (`CaptureInclusion::admits` in platevault-model): the Project's explicit
 * choice holds; a light that follows the Library is in only while the
 * Library has it settled Usable. Every row, loaded or not, counts through
 * here, so the fraction, the Unusable label and the row menu cannot
 * disagree: included + every excluded kind = total.
 */
import type { ApplicableQuality, ProjectCapture_Serialize } from "@/api/ipc"

/** The Library's quality for one held light: its logical quality over its live copies, or null when no copy is live. */
export type LiveQuality = ApplicableQuality | null

/** Where one light stands: in, out as settled Unusable, out by the user, or out for any other reason (pending recheck, changed bytes, unreviewed, conflicting, no live copy). */
export type FrameDecision = "included" | "unusable" | "user" | "other"

export interface FrameCount {
  included: number
  total: number
  unusableExcluded: number
  userExcluded: number
  otherExcluded: number
  /** Of `otherExcluded`, the lights left out only because a cancelled scan left their check pending (LIB-FR-19). */
  awaitingVerification: number
}

/**
 * The decision for one light. `live` is undefined while the session's
 * Library read has not arrived: the stored choice and its basis stand.
 */
export function frameDecision(capture: ProjectCapture_Serialize, live: LiveQuality | undefined): FrameDecision {
  const { inclusion } = capture
  if (inclusion.state === "excluded" && inclusion.basis === "user") return "user"
  if (live === undefined) return inclusion.state === "included" ? "included" : "unusable"
  if (live === null) return "other"
  if (inclusion.state === "included" && inclusion.basis === "explicit") return "included"
  return live === "usable" ? "included" : live === "unusable" ? "unusable" : "other"
}

/** One session's count. `live` is undefined for a session whose Library read has not arrived. */
export function frameCount(captures: readonly ProjectCapture_Serialize[], live: ((capture: ProjectCapture_Serialize) => LiveQuality) | undefined): FrameCount {
  const count: FrameCount = { included: 0, total: captures.length, unusableExcluded: 0, userExcluded: 0, otherExcluded: 0, awaitingVerification: 0 }
  for (const c of captures) {
    const decision = frameDecision(c, live?.(c))
    if (decision === "included") count.included++
    else if (decision === "unusable") count.unusableExcluded++
    else if (decision === "user") count.userExcluded++
    else {
      count.otherExcluded++
      const quality = live?.(c)
      if (quality && typeof quality === "object" && "verification_pending" in quality) count.awaitingVerification++
    }
  }
  return count
}
