/**
 * Where the Targets filter bar's criteria start (PLAN-TGT-FR-15, owner
 * 2026-12-10). The bar's search, Catalogues and edited criteria go to the
 * library with the list request (`TargetsQuery.text`, `.catalogues`,
 * `.criteria`), which filters every row before it pages and plans under the
 * edited criteria, so the chosen darkness level and a match past the first
 * page both count.
 */
import type { PlanCriteriaValues, TargetsPage_Serialize } from "@/api/ipc"
import { MOON_BANDS } from "@/components/domain/moon-curve"

/**
 * The criteria the bar starts from: the ones the library planned the page
 * under (`criteria`: the Project's effective criteria with `?project=`, else
 * the library's). The bar edits all of them: altitude, darkness, each band's
 * Moon curve and the shortest window.
 */
export function initialCriteria(input: { page: Pick<TargetsPage_Serialize, "criteria"> | null }): PlanCriteriaValues | null {
  return input.page?.criteria.values ?? null
}

export function sameCriteria(a: PlanCriteriaValues | null, b: PlanCriteriaValues | null): boolean {
  return fingerprint(a) === fingerprint(b)
}

/** The values in a fixed order, so objects that differ only in key order are the same criteria. */
function fingerprint(values: PlanCriteriaValues | null): string {
  if (!values) return ""
  return JSON.stringify([values.minAltitudeDeg, values.darkness, values.minDurationMinutes, MOON_BANDS.map((band) => [values.moon[band].distanceDeg, values.moon[band].widthDays])])
}
