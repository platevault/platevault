/**
 * The library's default planning criteria (PLAN-FR-11/12, D-W175): the one
 * source Home's Tonight and calendar are computed with. The library reads
 * them on its side (`home_dashboard`, `planning_calendar`); Home only reads
 * and saves them here. A new library holds the seed, so they always read.
 *
 * The form checks the ranges the library refuses (`PlanCriteria::validate`)
 * on their field before it saves. Refusal paths are mapped by the shared
 * PlanCriteria dialog, and the dialog shows the library's named field.
 */
import type { Darkness, PlanCriteria, PlanCriteriaValues } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import type { FieldErrors } from "@/components/app/form-dialog"
import type { Messages } from "@/lib/i18n"

export const homeCriteriaQuery = () => libraryQuery("planningLibraryCriteria")

/**
 * The library seed (`PlanCriteriaValues::SEED`, D-W175: 30°, astronomical, spec 047's curves, 60 minutes).
 * The editable draft that repairs a stored library row too corrupt to decode: it needs no old values.
 */
export const SEED_CRITERIA: PlanCriteriaValues = {
  minAltitudeDeg: 30,
  darkness: "astronomical",
  moon: {
    L: { distanceDeg: 120, widthDays: 14 },
    R: { distanceDeg: 120, widthDays: 14 },
    G: { distanceDeg: 120, widthDays: 14 },
    B: { distanceDeg: 120, widthDays: 14 },
    Ha: { distanceDeg: 60, widthDays: 7 },
    SII: { distanceDeg: 60, widthDays: 7 },
    OIII: { distanceDeg: 110, widthDays: 10 },
  },
  minDurationMinutes: 60,
}

/** The Moon limit's kind, or `""` before the user chooses one. */
export type MoonKind = PlanCriteria["moon"]["kind"] | ""

/** The criteria as the form edits them: `null` and `""` are not chosen yet. */
export interface CriteriaDraft {
  minAltitudeDeg: number | null
  darkness: Darkness | ""
  moon: MoonKind
  minSeparationDeg: number | null
  minDurationMinutes: number | null
}

export type CriteriaField = keyof CriteriaDraft
/** The longest minimum window the library takes, in minutes (`MAX_MINUTES`). */
const MAX_MINUTES = 1440

/** The draft of stored criteria, or an empty one when none are stored. */
export function draftOf(criteria: PlanCriteria | null): CriteriaDraft {
  if (!criteria) return { minAltitudeDeg: null, darkness: "", moon: "", minSeparationDeg: null, minDurationMinutes: null }
  return {
    minAltitudeDeg: criteria.minAltitudeDeg,
    darkness: criteria.darkness,
    moon: criteria.moon.kind,
    minSeparationDeg: criteria.moon.kind === "min_separation" ? criteria.moon.minSeparationDeg : null,
    minDurationMinutes: criteria.minDurationMinutes,
  }
}

/** Home's draft: the library keeps no flat Moon limit for Home, so the Moon is always `none`. */
export function homeDraftOf(criteria: PlanCriteria | null): CriteriaDraft {
  return { ...draftOf(criteria), moon: "none", minSeparationDeg: null }
}

/** Each field's message while it fails the library's ranges; none once the draft is whole and valid. */
export function criteriaErrors(m: Messages, draft: CriteriaDraft): FieldErrors<CriteriaField> {
  const altitude = draft.minAltitudeDeg
  const minutes = draft.minDurationMinutes
  const separation = draft.minSeparationDeg
  return {
    minAltitudeDeg: altitude !== null && Number.isFinite(altitude) && altitude >= 0 && altitude < 90 ? undefined : m.criteria_error_altitude(),
    darkness: draft.darkness === "" ? m.criteria_error_choose() : undefined,
    moon: draft.moon === "" ? m.criteria_error_choose() : undefined,
    minSeparationDeg:
      draft.moon !== "min_separation" || (separation !== null && Number.isFinite(separation) && separation > 0 && separation < 180) ? undefined : m.criteria_error_separation(),
    minDurationMinutes: minutes !== null && Number.isInteger(minutes) && minutes >= 1 && minutes <= MAX_MINUTES ? undefined : m.criteria_error_duration(),
  }
}

/** The criteria a whole draft sets; `null` while a field is missing. */
export function criteriaOf(draft: CriteriaDraft): PlanCriteria | null {
  const { minAltitudeDeg, darkness, moon, minSeparationDeg, minDurationMinutes } = draft
  if (minAltitudeDeg === null || darkness === "" || moon === "" || minDurationMinutes === null) return null
  if (moon === "min_separation") {
    if (minSeparationDeg === null) return null
    return { minAltitudeDeg, darkness, moon: { kind: moon, minSeparationDeg }, minDurationMinutes }
  }
  return { minAltitudeDeg, darkness, moon: { kind: moon }, minDurationMinutes }
}
