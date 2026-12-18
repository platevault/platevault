/**
 * The fields of Home's planning criteria (PLAN-FR-11/12): minimum altitude,
 * darkness, the Moon rule and the shortest window. Home's criteria dialog,
 * setup's Index step and Settings › Sites edit the same `CriteriaDraft`
 * (plan-criteria.ts) through them; no field starts with a value.
 */
import type { Darkness } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { NumberField, SelectField } from "@/components/app/fields"
import type { CriteriaDraft, CriteriaField, MoonKind } from "./plan-criteria"

const DARKNESS: readonly Darkness[] = ["civil", "nautical", "astronomical"]
const MOON: readonly Exclude<MoonKind, "">[] = ["none", "below_horizon", "min_separation"]

export interface PlanCriteriaFieldsProps {
  values: CriteriaDraft
  set: (patch: Partial<CriteriaDraft>) => void
  /** The message a field shows now, including a refusal the library named. */
  errorOf: (field: CriteriaField) => string | undefined
  /** Mark a failing field invalid with no error line (first-run setup). */
  quiet?: boolean
  /**
   * Show the Moon rule. Home's criteria carry no flat Moon limit (the library
   * refuses one: per-band Moon curves hold it), so Home's own dialog and
   * setup pass `false`; the filter bars keep it.
   */
  moon?: boolean
}

export function PlanCriteriaFields({ values, set, errorOf, quiet = false, moon: showMoon = true }: PlanCriteriaFieldsProps) {
  const m = useMessages()
  const problem = (field: CriteriaField) => (quiet ? { invalid: errorOf(field) !== undefined } : { error: errorOf(field) })
  const darkness: Record<Darkness, string> = { civil: m.criteria_darkness_civil(), nautical: m.criteria_darkness_nautical(), astronomical: m.criteria_darkness_astronomical() }
  const moon: Record<Exclude<MoonKind, "">, string> = { none: m.criteria_moon_none(), below_horizon: m.criteria_moon_below_horizon(), min_separation: m.criteria_moon_min_separation() }
  const choose = { value: "" as const, label: m.status_not_set(), disabled: true }
  return (
    <>
      <NumberField label={m.criteria_min_altitude()} tip={m.criteria_min_altitude_tip()} unit={m.criteria_unit_degrees()} min={0} max={89.9} step={1} value={values.minAltitudeDeg} onChange={(minAltitudeDeg) => set({ minAltitudeDeg })} {...problem("minAltitudeDeg")} />
      <SelectField
        label={m.criteria_darkness()}
        tip={m.criteria_darkness_tip()}
        value={values.darkness}
        options={[choose, ...DARKNESS.map((value) => ({ value, label: darkness[value] }))]}
        onChange={(next) => set({ darkness: next })}
        {...problem("darkness")}
      />
      {showMoon ? (
      <SelectField
        label={m.criteria_moon()}
        tip={m.criteria_moon_tip()}
        value={values.moon}
        options={[choose, ...MOON.map((value) => ({ value, label: moon[value] }))]}
        onChange={(next) => set({ moon: next })}
        {...problem("moon")}
      />
      ) : null}
      {showMoon && values.moon === "min_separation" ? (
        <NumberField label={m.criteria_min_separation()} tip={m.criteria_min_separation_tip()} unit={m.criteria_unit_degrees()} min={1} max={179} step={1} value={values.minSeparationDeg} onChange={(minSeparationDeg) => set({ minSeparationDeg })} {...problem("minSeparationDeg")} />
      ) : null}
      <NumberField label={m.criteria_min_duration()} tip={m.criteria_min_duration_tip()} unit={m.criteria_unit_minutes()} min={1} max={1440} step={5} value={values.minDurationMinutes} onChange={(minDurationMinutes) => set({ minDurationMinutes })} {...problem("minDurationMinutes")} />
    </>
  )
}
