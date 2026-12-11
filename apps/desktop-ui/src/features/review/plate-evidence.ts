/**
 * The histogram a frame's first plane describes (PIX-FR-03, PIX-FR-04): the
 * library's linear valid-sample statistics, never the stretched display.
 */
import type { PlanePreview } from "@/api/ipc"
import type { HistogramData } from "@/components/domain/histogram"

/**
 * Null when the plane has no valid sample. Saturated and invalid counts are
 * left to the mask row, which names each kind, so the caption does not say
 * them twice.
 */
export function planeHistogram(plane: PlanePreview, size: { width: number; height: number }): HistogramData | null {
  const { statistics } = plane
  if (statistics.valid === 0 || statistics.histogram.length === 0 || statistics.median === null || statistics.mad === null || statistics.max === null) return null
  return {
    bins: statistics.histogram,
    rangeMax: statistics.max,
    median: statistics.median,
    mad: statistics.mad,
    above: 0,
    saturated: 0,
    invalid: 0,
    samples: statistics.valid,
    min: statistics.min,
    max: statistics.max,
    total: size.width * size.height,
  }
}
