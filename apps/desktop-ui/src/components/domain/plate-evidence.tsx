/**
 * What sits under a frame's plate (PIX-FR-03, PIX-FR-09): the linear
 * histogram, the masked samples by kind, and the state of the full-resolution
 * tiles. `PlateStack` gives the plate the room above it. The data comes from
 * the library's plane statistics, never from the stretched raster.
 */
import type { ReactNode } from "react"
import type { MaskCounts } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionError } from "@/components/app/feedback"
import { formatCount } from "@/lib/format"
import { Histogram, type HistogramData } from "./histogram"

/** The masked samples that stay visible, in the order the plate names them. */
export const MASK_KINDS = ["saturated", "nan", "posInf", "negInf", "blank"] as const satisfies readonly (keyof MaskCounts)[]

/** The level-0 tiles a zoomed plate or the corner inspector asked for. */
export interface DetailState {
  total: number
  loaded: number
  failed: number
  onRetry: () => void
}

export interface PlateEvidenceProps {
  /** The linear histogram, or null when the plane has no valid sample. */
  histogram: HistogramData | null
  /** The plane the histogram and masks describe, in words; null when the frame reports no plane. */
  basis: string | null
  /** Masked samples of the plane; null when the frame reports no plane. */
  masks: MaskCounts | null
  detail: DetailState
}

/** The plate over its evidence: the plate takes the height the evidence leaves. */
export function PlateStack({ children, evidence }: { children: ReactNode; evidence: ReactNode }) {
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1">{children}</div>
      {evidence}
    </div>
  )
}

/** Null when there is nothing to say: no plane and no failed tile. */
export function PlateEvidence({ histogram, basis, masks, detail }: PlateEvidenceProps) {
  const m = useMessages()
  const label: Record<(typeof MASK_KINDS)[number], (count: string) => string> = {
    saturated: (count) => m.review_plate_mask_saturated({ count }),
    nan: (count) => m.review_plate_mask_nan({ count }),
    posInf: (count) => m.review_plate_mask_pos_inf({ count }),
    negInf: (count) => m.review_plate_mask_neg_inf({ count }),
    blank: (count) => m.review_plate_mask_blank({ count }),
  }
  const named = masks ? MASK_KINDS.filter((kind) => masks[kind] > 0).map((kind) => label[kind](formatCount(masks[kind]))) : []
  const waiting = detail.total - detail.loaded - detail.failed
  if (!masks && detail.failed === 0) return null
  return (
    <div className="flex shrink-0 items-start gap-4 border-t border-border px-2 py-1" data-plate-evidence>
      {masks ? (
        <div className="w-60 shrink-0">
          {basis ? (
            <p className="text-xs text-muted-foreground" data-plate-basis="">
              {m.review_plate_plane({ basis })}
            </p>
          ) : null}
          {histogram ? (
            <Histogram data={histogram} />
          ) : (
            <p className="text-xs text-muted-foreground" data-no-valid="">
              {m.review_plate_no_valid()}
            </p>
          )}
        </div>
      ) : null}
      <div className="min-w-0 flex-1 space-y-1">
        {detail.failed > 0 ? (
          <div data-detail-failed="">
            <ActionError message={m.review_plate_detail_failed({ failed: detail.failed, total: detail.total })} onRetry={detail.onRetry} retryVariant="ghost" />
          </div>
        ) : waiting > 0 ? (
          <p className="text-xs text-muted-foreground tabular-nums" data-detail-pending="">
            {m.review_plate_detail_pending({ done: detail.loaded, total: detail.total })}
          </p>
        ) : null}
        {named.length > 0 ? (
          <p className="text-xs text-warning tabular-nums" data-mask-evidence="">
            {named.join(" · ")}
          </p>
        ) : null}
      </div>
    </div>
  )
}
