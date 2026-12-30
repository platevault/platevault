/**
 * The Planning box's criteria (J20 S7): each field of the plan criteria is
 * editable as this Project's override, and an overridden field has a reset to
 * the library default. A field that is not overridden shows the library
 * default as its value. A save replaces the whole override: a field left at
 * its inherited value goes as `null` (a Moon band as missing), so it keeps
 * following the library.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ReactNode, useEffect, useRef, useState } from "react"
import { DARKNESS_LEVELS, library, PLAN_CRITERIA_LIMITS as LIMITS, type PlanCriteriaOverride, type PlanCriteriaValues, type PlanMoonCurve, type ProjectPlanCriteria } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { Box, BoxTable } from "@/components/app/box"
import type { Column } from "@/components/app/contracts"
import { ActionError } from "@/components/app/feedback"
import { NumberField, SelectField } from "@/components/app/fields"
import { isConflict, readFailureText } from "@/components/app/run-result"
import { curveInvalid, DISTANCE, MOON_BANDS, WIDTH } from "@/components/domain/moon-curve"
import { darknessLabels } from "@/components/domain/plan-criteria"
import type { Messages } from "@/lib/i18n"

type Band = (typeof MOON_BANDS)[number]
type Scalar = "minAltitudeDeg" | "darkness" | "minDurationMinutes"
interface Row {
  id: Scalar | Band
}
const isBand = (id: Row["id"]): id is Band => (MOON_BANDS as readonly string[]).includes(id)
/** The unit shown beside a number, so "30" reads as "30 °" on screen as well as to a screen reader. */
const withUnit = (field: ReactNode, unit: string) => (
  <>
    {field} <span aria-hidden="true">{unit}</span>
  </>
)
const nameOf = (m: Messages, id: Scalar): string => ({ minAltitudeDeg: m.criteria_min_altitude(), darkness: m.criteria_darkness(), minDurationMinutes: m.criteria_min_duration() })[id]

/** The override a draft saves: only what departs from the library's value, or what is overridden already, stays an override. */
export function overrideOf(read: ProjectPlanCriteria, draft: PlanCriteriaValues): PlanCriteriaOverride {
  const { values, sources } = read.effective
  const keep = <K extends Scalar>(key: K) => (sources[key] === "project" || draft[key] !== values[key] ? draft[key] : null)
  const moon: PlanCriteriaOverride["moon"] = {}
  for (const band of MOON_BANDS) {
    const same = draft.moon[band].distanceDeg === values.moon[band].distanceDeg && draft.moon[band].widthDays === values.moon[band].widthDays
    if (sources.moon[band] === "project" || !same) moon[band] = draft.moon[band]
  }
  return { minAltitudeDeg: keep("minAltitudeDeg"), darkness: keep("darkness"), moon, minDurationMinutes: keep("minDurationMinutes") }
}

/** A reset in flight: the values it started from, the field it clears, and the draft as last edited (edits typed while the new values load count). */
interface Carry {
  base: PlanCriteriaValues
  field: Scalar | Band
  draft: PlanCriteriaValues
}

/** What the draft changed from `base`, leaving out the field a reset clears. */
function editsOf(base: PlanCriteriaValues, draft: PlanCriteriaValues, field: Scalar | Band): Partial<PlanCriteriaValues> {
  const kept: Partial<PlanCriteriaValues> = {}
  const moon: Partial<PlanCriteriaValues["moon"]> = {}
  for (const key of ["minAltitudeDeg", "darkness", "minDurationMinutes"] as const) if (key !== field && draft[key] !== base[key]) Object.assign(kept, { [key]: draft[key] })
  for (const band of MOON_BANDS) if (band !== field && JSON.stringify(draft.moon[band]) !== JSON.stringify(base.moon[band])) moon[band] = draft.moon[band]
  return { ...kept, moon: moon as PlanCriteriaValues["moon"] }
}

/** The bands to show: those the Project's goals use, plus any with a Project override; every band when no goal names one. */
export function bandsFor(goalChannels: readonly string[], overridden: (band: Band) => boolean): readonly Band[] {
  if (goalChannels.length === 0) return MOON_BANDS
  return MOON_BANDS.filter((band) => goalChannels.includes(band) || overridden(band))
}

export function PlanCriteriaOverrides({ projectId, locked = false, goalChannels = [] }: { projectId: string; locked?: boolean; goalChannels?: readonly string[] }) {
  const m = useMessages()
  /** Unsaved edits that survive a reset: the reset save re-keys the form, which would otherwise start them over. */
  const carry = useRef<Carry | null>(null)
  const read = useQuery(libraryQuery("projectPlanCriteria", projectId))
  if (read.error) return <ActionError message={readFailureText(m, read.error)} onRetry={() => void read.refetch()} />
  if (!read.data) return null
  // A save or a re-read at another revision starts the draft over from what the library now says.
  return <CriteriaForm key={`${read.data.revision}:${read.data.effective.libraryRevision}`} read={read.data} locked={locked} carry={carry} goalChannels={goalChannels} />
}

function CriteriaForm({ read, locked, carry, goalChannels }: { read: ProjectPlanCriteria; locked: boolean; carry: { current: Carry | null }; goalChannels: readonly string[] }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, sources } = read.effective
  const [draft, setDraft] = useState<PlanCriteriaValues>(() => {
    const pending = carry.current
    carry.current = null
    const kept = pending && editsOf(pending.base, pending.draft, pending.field)
    return kept ? { ...values, ...kept, moon: { ...values.moon, ...kept.moon } } : values
  })
  useEffect(() => {
    if (carry.current) carry.current.draft = draft
  }, [draft, carry])
  const save = (override: PlanCriteriaOverride) => async () => {
    const result = await library.projectSavePlanCriteria(read.projectId, override, read.revision)
    if (result.ok || isConflict(result))
      await Promise.all(["projectPlanCriteria", "planningProjectWindows", "planningTargetRows"].map((c) => client.invalidateQueries({ queryKey: libraryKey(c as "projectPlanCriteria") })))
    return result
  }
  const invalid =
    MOON_BANDS.some((band) => Object.values(curveInvalid(draft.moon[band])).some(Boolean)) || !(draft.minAltitudeDeg >= LIMITS.altitudeMinDeg && draft.minAltitudeDeg <= LIMITS.altitudeMaxDeg) || !Number.isInteger(draft.minDurationMinutes) || draft.minDurationMinutes < LIMITS.minutesMin || draft.minDurationMinutes > LIMITS.minutesMax
  const dirty = JSON.stringify(draft) !== JSON.stringify(values)
  const label = m.settings_save()
  const saveAction: Action = {
    id: "planning-criteria-save",
    label,
    kind: "primary",
    unavailable: dirty && !invalid ? undefined : { action: label, reason: invalid ? m.criteria_error_choose() : m.status_not_set(), blockers: [] },
    run: save(overrideOf(read, draft)),
  }
  /** Clears one field of the stored override, leaving every other stored override and any unsaved edit alone. */
  const reset = (id: string, field: Scalar | Band, clear: (o: PlanCriteriaOverride) => PlanCriteriaOverride): Action => ({
    id,
    label: m.plan_criteria_reset(),
    run: async () => {
      carry.current = { base: values, field, draft }
      const result = await save(clear(read.override))()
      if (!result.ok) carry.current = null
      return result
    },
  })
  const curve = (band: Band, patch: Partial<PlanMoonCurve>) => setDraft({ ...draft, moon: { ...draft.moon, [band]: { ...draft.moon[band], ...patch } } })
  const darkness = darknessLabels(m)
  const num = (value: number) => (Number.isNaN(value) ? null : value)
  const rows: Row[] = [{ id: "minAltitudeDeg" }, { id: "darkness" }, { id: "minDurationMinutes" }, ...bandsFor(goalChannels, (band) => sources.moon[band] === "project").map((band): Row => ({ id: band }))]
  const columns: Column<Row>[] = [
    { id: "criterion", static: true, header: m.plan_criteria(), cell: (r) => (isBand(r.id) ? r.id : nameOf(m, r.id)), rowHeader: true },
    {
      id: "value",
      static: true,
      header: m.ds_value_column(),
      cell: (r) => {
        if (locked) return isBand(r.id) ? `${values.moon[r.id].distanceDeg} ${m.criteria_unit_degrees()}` : r.id === "darkness" ? darkness[values.darkness] : r.id === "minAltitudeDeg" ? `${values.minAltitudeDeg} ${m.criteria_unit_degrees()}` : `${values.minDurationMinutes} ${m.criteria_unit_minutes()}`
        if (r.id === "minAltitudeDeg") return withUnit(<NumberField hideLabel label={nameOf(m, r.id)} unit={m.criteria_unit_degrees()} min={LIMITS.altitudeMinDeg} max={LIMITS.altitudeMaxDeg} step={1} value={num(draft.minAltitudeDeg)} onChange={(v) => setDraft({ ...draft, minAltitudeDeg: v ?? Number.NaN })} />, m.criteria_unit_degrees())
        if (r.id === "darkness") return <SelectField hideLabel label={nameOf(m, r.id)} value={draft.darkness} options={DARKNESS_LEVELS.map((value) => ({ value, label: darkness[value] }))} onChange={(next) => setDraft({ ...draft, darkness: next })} />
        if (r.id === "minDurationMinutes") return withUnit(<NumberField hideLabel label={nameOf(m, r.id)} unit={m.criteria_unit_minutes()} min={LIMITS.minutesMin} max={LIMITS.minutesMax} step={5} value={num(draft.minDurationMinutes)} onChange={(v) => setDraft({ ...draft, minDurationMinutes: v ?? Number.NaN })} />, m.criteria_unit_minutes())
        const band = r.id
        return withUnit(<NumberField hideLabel label={m.moon_limits_cell({ band, field: m.tonight_curve_separation() })} unit={m.criteria_unit_degrees()} min={DISTANCE.min} max={DISTANCE.max} step={1} value={num(draft.moon[band].distanceDeg)} onChange={(v) => curve(band, { distanceDeg: v ?? Number.NaN })} invalid={curveInvalid(draft.moon[band]).distanceDeg} />, m.criteria_unit_degrees())
      },
    },
    {
      id: "width",
      static: true,
      header: m.fields_label_unit({ label: m.tonight_curve_width(), unit: m.tonight_curve_days_unit() }),
      cell: (r) => {
        if (!isBand(r.id)) return null
        const band = r.id
        if (locked) return `${values.moon[band].widthDays} ${m.tonight_curve_days_unit()}`
        return withUnit(<NumberField hideLabel label={m.moon_limits_cell({ band, field: m.tonight_curve_width() })} unit={m.tonight_curve_days_unit()} min={WIDTH.min} max={WIDTH.max} step={0.5} value={num(draft.moon[band].widthDays)} onChange={(v) => curve(band, { widthDays: v ?? Number.NaN })} invalid={curveInvalid(draft.moon[band]).widthDays} />, m.tonight_curve_days_unit())
      },
    },
    {
      id: "reset",
      static: true,
      header: m.settings_default(),
      cell: (r) => {
        if (locked) return null
        if (isBand(r.id)) {
          const band = r.id
          return sources.moon[band] === "project" ? <ActionButton action={reset(`planning-reset-moon-${band}`, band, (o) => ({ ...o, moon: Object.fromEntries(Object.entries(o.moon).filter(([b]) => b !== band)) }))} size="xs" /> : null
        }
        const key = r.id
        return sources[key] === "project" ? <ActionButton action={reset(`planning-reset-${key}`, key, (o) => ({ ...o, [key]: null }))} size="xs" /> : null
      },
    },
  ]
  return (
    <Box id="planning-criteria" level={3} title={m.plan_criteria()} flush actions={locked ? undefined : <ActionButton action={saveAction} />}>
      <BoxTable label={m.plan_criteria()} rows={rows} columns={columns} getRowId={(r) => r.id} empty={m.status_not_set()} />
    </Box>
  )
}
