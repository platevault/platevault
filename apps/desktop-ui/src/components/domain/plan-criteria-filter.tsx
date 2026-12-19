/**
 * A list's filter row with planning criteria (owner 2026-12-10; Targets,
 * PLAN-TGT-FR-15): the host's filter controls (`FilterControls`), then the
 * criteria fields inline, then the host's actions, the match count in every
 * state, and Clear filters only while a filter is on. The criteria only filter the list; the host never saves them.
 * A failing field is marked invalid with no message (`quiet`).
 */
import type { ReactNode } from "react"
import { useMessages } from "@/app/preferences"
import { Button } from "@/components/ui/button"
import type { CriteriaDraft, CriteriaField } from "./plan-criteria"
import { MoonBandFields, type MoonBandFieldsProps } from "./moon-band-fields"
import { PlanCriteriaFields } from "./plan-criteria-fields"

export interface CriteriaFilterBarProps {
  /** The search, facets and presets: `FilterControls`. */
  controls: ReactNode
  /** Names the criteria group. */
  label: string
  values: CriteriaDraft
  set: (patch: Partial<CriteriaDraft>) => void
  /** Whether a field fails; it is marked, never explained. */
  invalid: (field: CriteriaField) => boolean
  /**
   * The Moon curve of every band, edited in place on a row of its own. Given,
   * it replaces the flat Moon choice in the criteria fields.
   */
  moon?: MoonBandFieldsProps
  /** Host actions after the criteria, such as Clear Project. */
  actions?: ReactNode
  /** A filter is on: Clear filters shows. */
  active: boolean
  /** "3 matches", shown in every state. */
  matchLabel: string
  onClear: () => void
}

export function CriteriaFilterBar({ controls, label, values, set, invalid, moon, actions, active, matchLabel, onClear }: CriteriaFilterBarProps) {
  const m = useMessages()
  return (
    <div data-criteria-filter-bar className="flex flex-wrap items-end gap-x-3 gap-y-2">
      {controls}
      <div role="group" aria-label={label} className="flex flex-wrap items-end gap-2 *:w-40">
        <PlanCriteriaFields values={values} set={set} errorOf={(field) => (invalid(field) ? "" : undefined)} quiet moon={moon === undefined} />
      </div>
      {actions}
      <span data-match-count className="text-xs text-muted-foreground tabular-nums" aria-live="polite">
        {matchLabel}
      </span>
      {active ? (
        <Button size="sm" variant="ghost" onClick={onClear}>
          {m.filters_clear()}
        </Button>
      ) : null}
      {moon ? (
        <div className="basis-full overflow-x-auto">
          <MoonBandFields {...moon} />
        </div>
      ) : null}
    </div>
  )
}
