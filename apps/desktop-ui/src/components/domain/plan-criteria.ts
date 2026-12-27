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
import { DARKNESS_SUN_ANGLES, type Darkness, PLAN_CRITERIA_LIMITS as LIMITS, PLAN_CRITERIA_SEED, type PlanCriteria, type PlanCriteriaValues } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import type { FieldErrors } from "@/components/app/form-dialog"
import type { Messages } from "@/lib/i18n"

export const homeCriteriaQuery = () => libraryQuery("planningLibraryCriteria")

/**
 * The library seed (`PlanCriteriaValues::SEED`, D-W175), exported by the library.
 * The editable draft that repairs a stored library row too corrupt to decode: it needs no old values.
 */
export const SEED_CRITERIA: PlanCriteriaValues = PLAN_CRITERIA_SEED

/** The darkness labels, each naming the Sun angle the library exports (`Darkness::sun_angle_deg`). */
export function darknessLabels(m: Messages): Record<Darkness, string> {
  return {
    civil: m.criteria_darkness_civil({ angle: DARKNESS_SUN_ANGLES.civil }),
    nautical: m.criteria_darkness_nautical({ angle: DARKNESS_SUN_ANGLES.nautical }),
    astronomical: m.criteria_darkness_astronomical({ angle: DARKNESS_SUN_ANGLES.astronomical }),
  }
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
    minAltitudeDeg: altitude !== null && Number.isFinite(altitude) && altitude >= LIMITS.altitudeMinDeg && altitude <= LIMITS.altitudeMaxDeg ? undefined : m.criteria_error_altitude(),
    darkness: draft.darkness === "" ? m.criteria_error_choose() : undefined,
    moon: draft.moon === "" ? m.criteria_error_choose() : undefined,
    minSeparationDeg:
      draft.moon !== "min_separation" || (separation !== null && Number.isFinite(separation) && separation >= LIMITS.separationMinDeg && separation <= LIMITS.separationMaxDeg) ? undefined : m.criteria_error_separation(),
    minDurationMinutes: minutes !== null && Number.isInteger(minutes) && minutes >= LIMITS.minutesMin && minutes <= LIMITS.minutesMax ? undefined : m.criteria_error_duration(),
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
