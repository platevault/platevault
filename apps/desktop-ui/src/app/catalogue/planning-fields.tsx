/**
 * Catalogue entry (R9-COMPOSITION-PLAN §8.3; PLAN-FR-02, PLAN-FR-11/12):
 * the planning fields in components/domain. PlanCriteriaFields empty, as
 * setup's Index step first shows it (no value filled in, D-W170), and
 * filled with a Moon separation; PlanCriteriaDialog over no stored
 * criteria; MoonLimitsDialog over one library planning
 * criteria record, whose Save only resolves here. Captions are reviewer
 * labels; bands are band names.
 */
import { useState } from "react"
import type { LibraryPlanCriteria } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { FieldErrors } from "@/components/app/form-dialog"
import { curveInvalid, type MoonAvoidance } from "@/components/domain/moon-curve"
import { MoonLimitsDialog } from "@/components/domain/moon-limits"
import { WhyGuidance } from "@/components/domain/why-guidance"
import { CriteriaFilterBar } from "@/components/domain/plan-criteria-filter"
import { PlanCriteriaDialog } from "@/components/domain/plan-criteria-dialog"
import { type CriteriaDraft, type CriteriaField, criteriaErrors, draftOf } from "@/components/domain/plan-criteria"
import { PlanCriteriaFields } from "@/components/domain/plan-criteria-fields"
import { SkyDarknessField, sqmOverrideError } from "@/components/domain/sky-darkness-field"
import { Button } from "@/components/ui/button"
import { ComponentSection, Specimen } from "./specimen"
import { d } from "./dev-copy"

const CURVE = { distanceDeg: 120, widthDays: 7 }

const LIBRARY_CRITERIA: LibraryPlanCriteria = {
  revision: 3,
  criteria: {
    minAltitudeDeg: 30,
    darkness: "astronomical",
    moon: { L: CURVE, R: CURVE, G: CURVE, B: CURVE, Ha: { distanceDeg: 60, widthDays: 5 }, SII: { distanceDeg: 60, widthDays: 5 }, OIII: CURVE },
    minDurationMinutes: 60,
  },
}

function Criteria({ initial, showErrors }: { initial: CriteriaDraft; showErrors: boolean }) {
  const m = useMessages()
  const [values, setValues] = useState(initial)
  const errors: FieldErrors<CriteriaField> = showErrors ? criteriaErrors(m, values) : {}
  return (
    <div className="grid w-80 gap-3">
      <PlanCriteriaFields values={values} set={(patch) => setValues((v) => ({ ...v, ...patch }))} errorOf={(field) => errors[field]} />
    </div>
  )
}

function Darkness({ initial }: { initial: { bortleClass: number | null; sqmOverride: number | null } }) {
  const m = useMessages()
  const [values, setValues] = useState(initial)
  return (
    <div className="grid w-80 gap-3">
      <SkyDarknessField {...values} onChange={(patch) => setValues((v) => ({ ...v, ...patch }))} latitude={52.1} longitude={5.1} sqmError={sqmOverrideError(m, values.sqmOverride)} />
    </div>
  )
}

function FilterRow() {
  const m = useMessages()
  const [values, setValues] = useState(draftOf({ minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "none" }, minDurationMinutes: 60 }))
  const [moon, setMoon] = useState<MoonAvoidance>(LIBRARY_CRITERIA.criteria.moon)
  return (
    <CriteriaFilterBar
      controls={null}
      label={m.targets_filter_criteria()}
      values={values}
      set={(patch) => setValues((v) => ({ ...v, ...patch }))}
      invalid={(field) => criteriaErrors(m, values)[field] !== undefined}
      moon={{ label: m.criteria_moon(), values: moon, set: (band, field, value) => setMoon((v) => ({ ...v, [band]: { ...v[band], [field]: value } })), invalid: (band, field) => curveInvalid(moon[band])[field] }}
      active
      matchLabel={m.filter_bar_matches({ count: 3, n: "3" })}
      onClear={() => setValues(draftOf(null))}
    />
  )
}

export function PlanningFieldsCatalogue() {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const [criteriaOpen, setCriteriaOpen] = useState(false)
  return (
    <ComponentSection components={["PlanCriteriaFields", "PlanCriteriaDialog", "MoonLimitsDialog", "MoonBandFields", "CriteriaFilterBar", "WhyGuidance", "SkyDarknessField"]} description={d.catalogue_planning_fields_desc()}>
      <div className="grid max-w-3xl gap-4">
        <Specimen caption={d.catalogue_planning_fields_empty()}>
          <Criteria initial={draftOf(null)} showErrors={false} />
        </Specimen>
        <Specimen caption={d.catalogue_planning_fields_set()}>
          <Criteria initial={draftOf({ minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "min_separation", minSeparationDeg: 45 }, minDurationMinutes: 60 })} showErrors />
        </Specimen>
        <Specimen caption={d.catalogue_planning_fields_darkness_assumed()}>
          <Darkness initial={{ bortleClass: null, sqmOverride: null }} />
        </Specimen>
        <Specimen caption={d.catalogue_planning_fields_darkness_outside()}>
          <Darkness initial={{ bortleClass: 4, sqmOverride: 19.5 }} />
        </Specimen>
        <Specimen caption={d.catalogue_planning_fields_darkness_invalid()}>
          <Darkness initial={{ bortleClass: 5, sqmOverride: 25 }} />
        </Specimen>
        <Specimen caption={m.targets_filter_criteria()}>
          <FilterRow />
        </Specimen>
        <Specimen caption={m.home_criteria_title()}>
          <Button variant="outline" onClick={() => setCriteriaOpen(true)}>
            {m.home_set_criteria()}
          </Button>
          <PlanCriteriaDialog record={LIBRARY_CRITERIA} open={criteriaOpen} onOpenChange={setCriteriaOpen} save={async () => ({ ok: true, data: null })} />
        </Specimen>
        <Specimen caption={d.catalogue_planning_fields_moon()}>
          <Button variant="outline" onClick={() => setOpen(true)}>
            {m.tonight_moon_limits()}
          </Button>
          <MoonLimitsDialog record={LIBRARY_CRITERIA} open={open} onOpenChange={setOpen} save={async () => ({ ok: true, data: null })} />
        </Specimen>
        <Specimen caption={m.target_why_guidance()}>
          <WhyGuidance m={m} bands={["L", "Ha"]} curves={LIBRARY_CRITERIA.criteria.moon} />
        </Specimen>
      </div>
    </ComponentSection>
  )
}
