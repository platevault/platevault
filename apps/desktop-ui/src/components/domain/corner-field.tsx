/**
 * CornerField (L2-domain): the corner inspector's nine 1:1 tiles with the
 * FieldMap of the same nine zones beside them, and a one-word switch that
 * steps the map through FWHM, eccentricity, stars and background.
 */
import { useState } from "react"
import { useMessages } from "@/app/preferences"
import { Button } from "@/components/ui/button"
import { CornerGrid, type CornerGridProps } from "./corner-grid"
import { type FieldMetric, type FieldTile, FieldMap, metricName } from "./field-map"

const METRICS: readonly FieldMetric[] = ["fwhm", "eccentricity", "stars", "background"]

/** The metric after `metric`, wrapping. */
export function nextMetric(metric: FieldMetric): FieldMetric {
  return METRICS[(METRICS.indexOf(metric) + 1) % METRICS.length]!
}

export interface CornerFieldProps extends CornerGridProps {
  /** The summaries of the same zones `stats` came from; null while they load (the map shows dashes). */
  summaries: readonly FieldTile[] | null
}

export function CornerField({ summaries, ...grid }: CornerFieldProps) {
  const m = useMessages()
  const [metric, setMetric] = useState<FieldMetric>("fwhm")
  return (
    <div className="flex min-h-0 min-w-0 flex-1 gap-2">
      <CornerGrid {...grid} />
      <div className="flex shrink-0 flex-col items-start gap-1 self-center">
        <Button variant="ghost" size="sm" aria-label={m.review_field_switch({ metric: metricName(m, metric) })} onClick={() => setMetric(nextMetric(metric))}>
          {metricName(m, metric)}
        </Button>
        <FieldMap tiles={summaries ?? []} metric={metric} label={grid.label} />
      </div>
    </div>
  )
}
