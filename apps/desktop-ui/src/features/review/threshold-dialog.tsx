/**
 * The Select by threshold… dialog (PIX-FR-15, J22 S7a): a measured metric,
 * above or below, and a value in the metric's unit. It reads how many frames
 * match and how many have no value as you type, and its action selects the
 * matches. It never marks: a mark on its selection asks first (PIX-FR-14).
 * It names the values' source, and FWHM and HFR take a cutoff in pixels or
 * arcseconds (PIX-AC-14). The counts sit in one polite status region, so a
 * screen reader hears them change while focus stays in the value.
 */
import type { MetricId, ReviewFrame_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { NumberField, SegmentedField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { KeyValueList } from "@/components/app/data"
import { formatCount } from "@/lib/format"
import { FRAME_METRICS, metricLabel } from "./columns"
import { ANGULAR_METRICS, type AngularUnit, type ThresholdDirection, thresholdSelection } from "./threshold"

export interface ThresholdChoice {
  metric: MetricId
  direction: ThresholdDirection
  value: number
  /** The cutoff's unit for an angular metric; null compares the values as measured. */
  unit: AngularUnit | null
  ids: string[]
}

export interface ThresholdDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  frames: readonly ReviewFrame_Serialize[]
  /** The metric the dialog opens on, when a plot started it; the first metric otherwise. */
  metric?: MetricId
  onSelect: (choice: ThresholdChoice) => void
}

interface Draft {
  metric: MetricId
  direction: ThresholdDirection
  unit: AngularUnit
  value: number | null
}

export function ThresholdDialog({ open, onOpenChange, frames, metric, onSelect }: ThresholdDialogProps) {
  const m = useMessages()
  const { values, set } = useDialogForm<Draft>(open, () => ({ metric: metric ?? "fwhm_median", direction: "above", unit: "px", value: null }))
  const angular = ANGULAR_METRICS.includes(values.metric)
  const unit: AngularUnit | null = angular ? values.unit : null
  const result = thresholdSelection(frames, values.metric, values.direction, values.value, unit)
  const label = m.review_select_frames({ count: result.ids.length })
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      size="sm"
      title={m.review_select_by_threshold()}
      confirm={{
        id: "select-by-threshold",
        label,
        kind: "primary",
        unavailable:
          values.value === null
            ? { action: label, reason: m.review_threshold_value_missing(), blockers: [] }
            : result.ids.length === 0
              ? { action: label, reason: m.review_empty_none(), blockers: [] }
              : undefined,
        run: () => {
          if (values.value === null) return
          onSelect({ metric: values.metric, direction: values.direction, value: values.value, unit, ids: result.ids })
        },
      }}
    >
      <SelectField label={m.review_threshold_metric()} value={values.metric} options={FRAME_METRICS.map((metric) => ({ value: metric, label: metricLabel(m, metric) }))} onChange={(metric) => set({ metric })} />
      <SegmentedField
        label={m.review_direction()}
        value={values.direction}
        options={[
          { value: "above", label: m.review_above() },
          { value: "below", label: m.review_below() },
        ]}
        onChange={(direction) => set({ direction })}
      />
      {angular && (
        <SegmentedField
          label={m.review_threshold_unit()}
          value={values.unit}
          options={[
            { value: "px", label: m.review_unit_px() },
            { value: "arcsec", label: m.review_unit_arcsec() },
          ]}
          onChange={(next) => set({ unit: next })}
        />
      )}
      <NumberField
        label={m.review_threshold_value()}
        unit={unit === "px" ? m.review_unit_px_symbol() : unit === "arcsec" ? m.review_unit_arcsec_symbol() : undefined}
        value={values.value}
        step={0.1}
        onChange={(value) => set({ value })}
      />
      <KeyValueList items={[{ label: m.review_threshold_source(), value: m.review_note_source_built_in() }]} />
      <div role="status" aria-live="polite" aria-atomic="true">
        <KeyValueList
          items={[
            { label: m.review_threshold_matches(), value: m.review_frames_count({ count: result.ids.length }) },
            ...(result.notMeasured.length > 0 ? [{ label: m.status_not_measured(), value: formatCount(result.notMeasured.length) }] : []),
            ...(result.noScale.length > 0 ? [{ label: m.review_threshold_no_scale(), value: formatCount(result.noScale.length) }] : []),
          ]}
        />
      </div>
    </FormDialog>
  )
}
