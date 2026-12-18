/**
 * Where the Targets filter bar's criteria start (PLAN-TGT-FR-15, owner
 * 2026-12-10). The bar's search, Catalogues and edited criteria go to the
 * library with the list request (`TargetsQuery.text`, `.catalogues`,
 * `.criteria`), which filters every row before it pages and plans under the
 * edited criteria, so the chosen darkness level and a match past the first
 * page both count.
 */
import type { PlanCriteria, PlanCriteriaValues, TargetsPage_Serialize } from "@/api/ipc"

/**
 * The criteria the bar starts from: the ones the library planned the page
 * under (`criteria`: the Project's effective criteria with `?project=`, else
 * the library's). The bar edits the three scalar fields; the Moon curves are
 * the effective ones and are edited in the Moon limits dialog.
 */
export function initialCriteria(input: { page: Pick<TargetsPage_Serialize, "criteria"> | null }): PlanCriteria | null {
  const values = input.page?.criteria.values
  if (!values) return null
  return { minAltitudeDeg: values.minAltitudeDeg, darkness: values.darkness, moon: { kind: "none" }, minDurationMinutes: values.minDurationMinutes }
}

/** The list request's criteria: the bar's edited fields over the page's effective values, whose Moon curves stay. */
export function valuesOf(edited: PlanCriteria, page: PlanCriteriaValues): PlanCriteriaValues {
  return { minAltitudeDeg: edited.minAltitudeDeg ?? page.minAltitudeDeg, darkness: edited.darkness, moon: page.moon, minDurationMinutes: edited.minDurationMinutes }
}

export function sameCriteria(a: PlanCriteria | null, b: PlanCriteria | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b)
}
