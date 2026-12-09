/**
 * The Select by threshold… dialog (PIX-FR-15, J22 S7a): a measured metric,
 * above or below, and a value in the metric's unit. It reads how many frames
 * match and how many have no value as you type, and its action selects the
 * matches. It never marks: a mark on its selection asks first (PIX-FR-14).
 */
import type { MetricId, ReviewFrame_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { NumberField, SegmentedField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { KeyValueList } from "@/components/app/data"
import { formatCount } from "@/lib/format"
import { FRAME_METRICS, metricLabel } from "./columns"
import { type ThresholdDirection, thresholdSelection } from "./threshold"

export interface ThresholdChoice {
  metric: MetricId
  direction: ThresholdDirection
  value: number
  ids: string[]
}

export interface ThresholdDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  frames: readonly ReviewFrame_Serialize[]
  onSelect: (choice: ThresholdChoice) => void
}

interface Draft {
  metric: MetricId
  direction: ThresholdDirection
  value: number | null
}

export function ThresholdDialog({ open, onOpenChange, frames, onSelect }: ThresholdDialogProps) {
  const m = useMessages()
  const { values, set } = useDialogForm<Draft>(open, () => ({ metric: "fwhm_median", direction: "above", value: null }))
  const result = thresholdSelection(frames, values.metric, values.direction, values.value)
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
          onSelect({ metric: values.metric, direction: values.direction, value: values.value, ids: result.ids })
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
      <NumberField label={m.review_threshold_value()} value={values.value} step={0.1} onChange={(value) => set({ value })} />
      <KeyValueList
        items={[
          { label: m.review_threshold_matches(), value: m.review_frames_count({ count: result.ids.length }) },
          ...(result.notMeasured.length > 0 ? [{ label: m.status_not_measured(), value: formatCount(result.notMeasured.length) }] : []),
        ]}
      />
    </FormDialog>
  )
}
