/**
 * Where the Targets filter bar's criteria start (PLAN-TGT-FR-15, owner
 * 2026-12-10). The bar's search, Catalogues and edited criteria go to the
 * library with the list request (`TargetsQuery.text`, `.catalogues`,
 * `.criteria`), which filters every row before it pages and plans under the
 * edited criteria, so the chosen darkness level and a match past the first
 * page both count.
 */
import type { PlanCriteria, TargetsPage_Serialize } from "@/api/ipc"

/**
 * The criteria the bar starts from: the ones the library would plan under
 * without the bar's edits (`storedCriteria`: the Project's basis with
 * `?project=`, else Home's), else Home's read on its own. The library reads a
 * Project's basis in one place (`planning_criteria`), so per-Project criteria
 * (astro_plan-irgkn, astro_plan-rpc8e) reach the bar without a change here.
 */
export function initialCriteria(input: { page: Pick<TargetsPage_Serialize, "storedCriteria"> | null; home: PlanCriteria | null }): PlanCriteria | null {
  return input.page?.storedCriteria ?? input.home
}

export function sameCriteria(a: PlanCriteria | null, b: PlanCriteria | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b)
}
