/**
 * The Targets filter bar (owner 2026-12-10, astro_plan-1pnd5): one visible
 * row above the list with every filter the page has, each in one place:
 * search, Catalogues, Suitable filters, Favourite, Presets and the planning
 * criteria, Clear Project in a Project's list, then the match count in every
 * state and Clear filters while a filter is on. The
 * table toolbar keeps only the table's own controls (rig, columns).
 *
 * The criteria fields start from `initialCriteria` (targets-filter.ts) and
 * only filter the list: editing them never saves criteria. A field outside
 * the library's ranges is marked invalid, and the list ignores the criteria
 * until they are whole and valid again.
 */
import { useState } from "react"
import type { PlanCriteria } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Facet } from "@/components/app/contracts"
import { type FacetPatch, type FilterPresets, FilterControls } from "@/components/app/filter-bar"
import { type CriteriaDraft, criteriaErrors, criteriaOf, draftOf } from "@/components/domain/plan-criteria"
import { CriteriaFilterBar } from "@/components/domain/plan-criteria-filter"
import { formatCount } from "@/lib/format"

/**
 * The criteria fields' edits, kept apart from where they start so the list
 * request can carry them before the page that names the starting criteria
 * has loaded. Until the first edit the fields show the starting criteria.
 */
export function useCriteriaFilter() {
  const m = useMessages()
  const [edited, setEdited] = useState<CriteriaDraft | null>(null)
  const errors = edited ? criteriaErrors(m, edited) : null
  const whole = edited && errors && Object.values(errors).every((e) => e === undefined) ? criteriaOf(edited) : null
  return {
    /** The edited criteria while whole and valid, for the list request; never saved. */
    whole,
    /** The fields as the bar shows them, from the criteria they start from. */
    bind: (initial: PlanCriteria | null): CriteriaFilter => {
      const draft = edited ?? draftOf(initial)
      return {
        draft,
        errors: errors ?? criteriaErrors(m, draft),
        changed: edited !== null && JSON.stringify(edited) !== JSON.stringify(draftOf(initial)),
        set: (patch) => setEdited({ ...draft, ...patch }),
        reset: () => setEdited(null),
      }
    },
  }
}

export interface CriteriaFilter {
  draft: CriteriaDraft
  errors: ReturnType<typeof criteriaErrors>
  /** The fields differ from the criteria they started from. */
  changed: boolean
  set: (patch: Partial<CriteriaDraft>) => void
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
      active={active}
      matchLabel={m.filter_bar_matches({ count: matchCount, n: formatCount(matchCount) })}
      onClear={onClear}
    />
  )
}
