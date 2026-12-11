/**
 * The histogram a frame's first plane describes (PIX-FR-03, PIX-FR-04): the
 * library's linear valid-sample statistics, never the stretched display.
 */
import type { FramePreview_Serialize, PlanePreview } from "@/api/ipc"
import type { useMessages } from "@/app/preferences"
import { formatCount } from "@/lib/format"
import type { HistogramData } from "@/components/domain/histogram"

/**
 * Null when the plane has no valid sample. Saturated and invalid counts are
 * left to the mask row, which names each kind, so the caption does not say
 * them twice.
 */
export function planeHistogram(plane: PlanePreview, size: { width: number; height: number }, integer = true): HistogramData | null {
  const { statistics } = plane
  if (statistics.valid === 0 || statistics.histogram.length === 0 || statistics.median === null || statistics.mad === null || statistics.max === null) return null
  return {
    bins: statistics.histogram,
    rangeMin: statistics.min ?? 0,
    rangeMax: statistics.max,
    integer,
    whole: true,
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

/** Whether plane values are whole numbers: an integer sample type stored without a fractional scale or offset. */
export function integerSamples(preview: Pick<FramePreview_Serialize, "sampleFormat" | "scaling">): boolean {
  const { scale, zero } = preview.scaling
  return !preview.sampleFormat.startsWith("float") && Number.isInteger(scale) && Number.isInteger(zero)
}

/** The plane a plate describes, in words: the basis the read returned. */
export function planeBasisWord(m: ReturnType<typeof useMessages>, basis: PlanePreview["basis"]): string {
  if (basis.kind === "mono") return m.measure_basis_mono()
  if (basis.kind === "cfa_mosaic") return m.measure_basis_cfa({ pattern: basis.pattern ?? "\u2013" })
  return m.measure_basis_channel({ index: formatCount(basis.index + 1), count: formatCount(basis.count) })
}
