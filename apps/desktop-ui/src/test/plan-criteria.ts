/**
 * The library planning criteria every test host answers with: the seed, as a
 * read returns them with every field from the library.
 */
import { type EffectivePlanCriteria, PLAN_CRITERIA_SEED, type PlanCriteriaValues } from "@/api/ipc"

/** The Moon curves are the tests' own: the specs assert these distinct numbers, not the registry's defaults. */
const CURVE = (distanceDeg: number, widthDays: number) => ({ distanceDeg, widthDays })
export const VALUES: PlanCriteriaValues = {
  ...PLAN_CRITERIA_SEED,
  moon: { L: CURVE(120, 14), R: CURVE(120, 14), G: CURVE(120, 14), B: CURVE(120, 14), Ha: CURVE(60, 7), SII: CURVE(60, 7), OIII: CURVE(110, 10) },
}
/** The library's own criteria as a read returns them: every field from the library. */
export const EFFECTIVE: EffectivePlanCriteria = {
  values: VALUES,
  sources: { minAltitudeDeg: "library", darkness: "library", moon: { L: "library", R: "library", G: "library", B: "library", Ha: "library", SII: "library", OIII: "library" }, minDurationMinutes: "library" },
  libraryRevision: 3,
  projectId: null,
  overrideRevision: null,
}
