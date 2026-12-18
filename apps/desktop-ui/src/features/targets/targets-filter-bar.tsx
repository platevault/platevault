/**
 * The Targets filter bar (owner 2026-12-10, astro_plan-1pnd5): one visible
 * row above the list with every filter the page has, each in one place:
 * search, Catalogues, Suitable filters, Favourite, Presets and the planning
 * criteria, Clear Project in a Project's list, then the match count in every
 * state and Clear filters while a filter is on. The
 * table toolbar keeps only the table's own controls (rig, columns).
 *
 * The criteria fields (altitude, darkness, each band's Moon curve and the
 * shortest window) start from `initialCriteria` (targets-filter.ts) and
 * only filter the list: editing them never saves criteria. A field outside
 * the library's ranges is marked invalid, and the list ignores the criteria
 * until they are whole and valid again. An edited band goes to the library
 * with its whole curve.
 */
import { useState } from "react"
import type { PlanCriteriaValues } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Facet } from "@/components/app/contracts"
import { type FacetPatch, type FilterPresets, FilterControls } from "@/components/app/filter-bar"
import { type CurveField, curveInvalid, MOON_BANDS, type MoonAvoidance, type MoonAvoidanceCurve } from "@/components/domain/moon-curve"
import { type CriteriaDraft, criteriaErrors, homeDraftOf } from "@/components/domain/plan-criteria"
import { CriteriaFilterBar } from "@/components/domain/plan-criteria-filter"
import { formatCount } from "@/lib/format"

type MoonBand = (typeof MOON_BANDS)[number]

/** The bar's fields as shown: the three scalar ones and every band's curve (the flat Moon choice is always `none` and never shown). */
interface Shown {
  fields: CriteriaDraft
  moon: MoonAvoidance
}

/** What the user changed, and only that: every other field follows the criteria the bar starts from. */
interface Edits {
  fields: Partial<CriteriaDraft>
  curves: Partial<Record<MoonBand, Partial<MoonAvoidanceCurve>>>
}

const EMPTY_CURVE = { distanceDeg: null, widthDays: null }

function startOf(start: PlanCriteriaValues | null): Shown {
  return {
    fields: homeDraftOf(start ? { minAltitudeDeg: start.minAltitudeDeg, darkness: start.darkness, moon: { kind: "none" }, minDurationMinutes: start.minDurationMinutes } : null),
    moon: start ? start.moon : { L: EMPTY_CURVE, R: EMPTY_CURVE, G: EMPTY_CURVE, B: EMPTY_CURVE, Ha: EMPTY_CURVE, SII: EMPTY_CURVE, OIII: EMPTY_CURVE },
  }
}

/**
 * The criteria fields over the criteria they start from (`start`: the last
 * unedited response's, null before the first). The edits are kept apart as
 * the changes only, so a field never edited follows `start` when it moves,
 * and an edit made before the first page loads counts once it has. Until the
 * first edit the fields show `start`.
 */
export function useCriteriaFilter(start: PlanCriteriaValues | null): CriteriaFilter {
  const m = useMessages()
  const [edits, setEdits] = useState<Edits | null>(null)
  const base = startOf(start)
  const shown: Shown = {
    fields: { ...base.fields, ...edits?.fields },
    moon: Object.fromEntries(MOON_BANDS.map((band) => [band, { ...base.moon[band], ...edits?.curves[band] }])) as MoonAvoidance,
  }
  const errors = criteriaErrors(m, shown.fields)
  const changed = edits !== null && JSON.stringify(shown) !== JSON.stringify(base)
  const whole = ((): PlanCriteriaValues | null => {
    if (!edits || !start || !Object.values(errors).every((e) => e === undefined)) return null
    if (MOON_BANDS.some((band) => Object.values(curveInvalid(shown.moon[band])).some(Boolean))) return null
    const { minAltitudeDeg, darkness, minDurationMinutes } = shown.fields
    if (minAltitudeDeg === null || darkness === "" || minDurationMinutes === null) return null
    // Every curve cell holds a number here: the check above found none missing or out of range.
    return { minAltitudeDeg, darkness, moon: shown.moon as PlanCriteriaValues["moon"], minDurationMinutes }
  })()
  return {
    whole,
    draft: shown.fields,
    moon: shown.moon,
    errors,
    changed,
    moonInvalid: (band, field) => changed && start !== null && curveInvalid(shown.moon[band])[field],
    set: (patch) => setEdits((e) => ({ curves: {}, ...e, fields: { ...e?.fields, ...patch } })),
    setMoon: (band, field, value) => setEdits((e) => ({ fields: {}, ...e, curves: { ...e?.curves, [band]: { ...e?.curves[band], [field]: value } } })),
    reset: () => setEdits(null),
  }
}

export interface CriteriaFilter {
  /** The edited criteria while whole and valid, for the list request; never saved. Null until the criteria it starts from are known. */
  whole: PlanCriteriaValues | null
  draft: CriteriaDraft
  /** Every band's curve as the bar shows it. */
  moon: MoonAvoidance
  errors: ReturnType<typeof criteriaErrors>
  /** The fields differ from the criteria they started from. */
  changed: boolean
  /** A curve cell is edited and outside the library's range. */
  moonInvalid: (band: MoonBand, field: CurveField) => boolean
  set: (patch: Partial<CriteriaDraft>) => void
  setMoon: (band: MoonBand, field: CurveField, value: number | null) => void
  reset: () => void
}

export interface TargetsFilterBarProps {
  search: { label: string; placeholder?: string; value: string; onChange: (value: string) => void }
  facets: Facet[]
  onFacets: (patch: FacetPatch) => void
  presets?: FilterPresets
  criteria: CriteriaFilter
  /** Shown before the count: Clear Project with a Project context. */
  actions?: Action[]
  /** A filter is on: Clear filters shows. */
  active: boolean
  /** Every row that matches, not only the page on hand. */
  matchCount: number
  onClear: () => void
}

export function TargetsFilterBar({ search, facets, onFacets, presets, criteria, actions, active, matchCount, onClear }: TargetsFilterBarProps) {
  const m = useMessages()
  return (
    <CriteriaFilterBar
      controls={<FilterControls search={search} facets={{ items: facets, onChange: onFacets }} presets={presets} />}
      actions={actions?.map((action) => <ActionButton key={action.id} action={action} />)}
      label={m.targets_filter_criteria()}
      values={criteria.draft}
      set={criteria.set}
      invalid={(field) => criteria.changed && criteria.errors[field] !== undefined}
      moon={{ label: m.criteria_moon(), values: criteria.moon, set: criteria.setMoon, invalid: criteria.moonInvalid }}
      active={active}
      matchLabel={m.filter_bar_matches({ count: matchCount, n: formatCount(matchCount) })}
      onClear={onClear}
    />
  )
}
