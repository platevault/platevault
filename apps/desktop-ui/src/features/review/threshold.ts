/**
 * Select by threshold… (PIX-FR-15, PIX-FR-08, J22 S7a): the frames whose
 * measured value for one metric is above or below a value. It only selects:
 * a mark on the selection it makes asks first (PIX-FR-14). A frame with no
 * value for the metric is named Not measured and never selected.
 */
import type { MetricId, ReviewFrame_Serialize } from "@/api/ipc"
import { metricOf } from "./columns"

export type ThresholdDirection = "above" | "below"

export interface ThresholdResult {
  /** The frames the threshold selects, in list order. */
  ids: string[]
  /** The frames with no measured value for the metric. */
  notMeasured: string[]
}

export function thresholdSelection(frames: readonly ReviewFrame_Serialize[], metric: MetricId, direction: ThresholdDirection, value: number | null): ThresholdResult {
  const ids: string[] = []
  const notMeasured: string[] = []
  for (const frame of frames) {
    const measured = metricOf(frame, metric)
    if (!measured) {
      notMeasured.push(frame.asset.id)
      continue
    }
    if (value === null) continue
    if (direction === "above" ? measured.value! > value : measured.value! < value) ids.push(frame.asset.id)
  }
  return { ids, notMeasured }
}
