/**
 * The Moon curve of every band as one compact grid of cells, for a filter
 * bar (Targets, PLAN-TGT-FR-15): a column per band, a row for the separation
 * at full Moon and one for the width. It is no table, so a page that holds
 * a list table keeps exactly one. Every cell edits in place; the host
 * decides what an edit does and never saves it here. A cell outside the
 * library's ranges is marked invalid with no message.
 */
import { Fragment } from "react"
import { useMessages } from "@/app/preferences"
import { NumberField } from "@/components/app/fields"
import { TipText } from "@/components/app/tips"
import { type CurveField, DISTANCE, MOON_BANDS, type MoonAvoidance, WIDTH } from "./moon-curve"

type MoonBand = (typeof MOON_BANDS)[number]

export interface MoonBandFieldsProps {
  /** Names the group. */
  label: string
  values: MoonAvoidance
  /** One cell edited: the band, which of its two numbers, the new value. */
  set: (band: MoonBand, field: CurveField, value: number | null) => void
  /** Whether a cell is marked invalid. */
  invalid: (band: MoonBand, field: CurveField) => boolean
}

export function MoonBandFields({ label, values, set, invalid }: MoonBandFieldsProps) {
  const m = useMessages()
  const rows: Array<{ field: CurveField; name: string; unit: string; tip: string; range: { min: number; max: number }; step: number }> = [
    { field: "distanceDeg", name: m.tonight_curve_separation(), unit: m.criteria_unit_degrees(), tip: m.moon_limits_separation_tip(), range: DISTANCE, step: 1 },
    { field: "widthDays", name: m.tonight_curve_width(), unit: m.tonight_curve_days_unit(), tip: m.moon_limits_width_tip(), range: WIDTH, step: 0.5 },
  ]
  return (
    <div role="group" aria-label={label} data-moon-bands className="grid grid-cols-[auto_repeat(7,5rem)] items-center gap-x-3 gap-y-1 text-xs">
      <span />
      {MOON_BANDS.map((band) => (
        <span key={band} className="font-medium">
          {band}
        </span>
      ))}
      {rows.map(({ field, name, unit, tip, range, step }) => (
        <Fragment key={field}>
          <span className="font-medium whitespace-nowrap">
            <TipText text={m.fields_label_unit({ label: name, unit })} tip={tip} />
          </span>
          {MOON_BANDS.map((band) => (
            <NumberField key={band} hideLabel label={m.moon_limits_cell({ band, field: name })} min={range.min} max={range.max} step={step} value={values[band][field]} onChange={(value) => set(band, field, value)} invalid={invalid(band, field)} />
          ))}
        </Fragment>
      ))}
    </div>
  )
}
