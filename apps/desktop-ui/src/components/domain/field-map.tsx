/**
 * FieldMap (L2-domain): one frame's nine zones as a 3 x 3 heatmap of one
 * measurement, so a gradient across the field reads at a glance next to
 * CornerGrid. Each cell prints its value and, for FWHM, eccentricity and
 * background, the ratio to the centre cell; colour is a sequential ramp of the
 * `--info` token over the nine values, never the only channel. A FWHM cell
 * `SOFT_RATIO` or more above the centre is marked soft in words. A zone with
 * fewer than `MIN_ZONE_STARS` fitted stars reads a dash for FWHM and
 * eccentricity, as the measurement crate reports no median there. The values
 * are the per-zone summaries the host passes, row by row from the top left.
 */
import { useMessages } from "@/app/preferences"
import { formatCount, formatDecimal } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { cn } from "@/lib/utils"
import { type TileId, tileIds, tileName } from "./corner-grid"

/** A zone this much above the centre in FWHM is flagged; the same as CornerGrid's. */
const SOFT_RATIO = 1.2
/** Fewest fitted stars a zone needs before its medians show (`MIN_ZONE_STARS` in subframe-metrics). */
const MIN_ZONE_STARS = 3

export type FieldMetric = "fwhm" | "eccentricity" | "stars" | "background"

/** One zone's summary, as `ZoneSummary` carries it. */
export interface FieldTile {
  fwhmPx: number | null
  eccentricity: number | null
  fittedCount: number
  background: number | null
}

export interface FieldMapProps {
  /** The nine zone summaries, row by row from the top left; fewer read as empty zones. */
  tiles: readonly FieldTile[]
  metric: FieldMetric
  /** Names the frame: "Light_0001.fits". */
  label: string
}

export function metricName(m: Messages, metric: FieldMetric): string {
  switch (metric) {
    case "fwhm":
      return m.review_field_fwhm()
    case "eccentricity":
      return m.review_field_eccentricity()
    case "stars":
      return m.review_field_stars()
    case "background":
      return m.review_field_background()
  }
}

/** The value a zone shows for `metric`; null when it has none. Star count is always a number. */
export function fieldValue(tile: FieldTile | undefined, metric: FieldMetric): number | null {
  if (!tile) return null
  if (metric === "stars") return tile.fittedCount
  if (metric === "background") return tile.background
  if (tile.fittedCount < MIN_ZONE_STARS) return null
  return metric === "fwhm" ? tile.fwhmPx : tile.eccentricity
}

function valueText(value: number | null, metric: FieldMetric): string {
  if (value === null) return "–"
  if (metric === "stars") return formatCount(value)
  return formatDecimal(value, metric === "background" ? 1 : 2)
}

export function FieldMap({ tiles, metric, label }: FieldMapProps) {
  const m = useMessages()
  const values = tileIds.map((_, i) => fieldValue(tiles[i], metric))
  const known = values.filter((v): v is number => v !== null)
  const lo = Math.min(...known)
  const span = Math.max(...known) - lo
  const centre = values[4] ?? null
  // The star count has no ratio: fewer stars is not "soft", and a ratio of counts reads as a defect score.
  const showRatio = metric !== "stars"
  return (
    <div role="group" aria-label={m.review_field_group({ label, metric: metricName(m, metric) })} data-field-map={metric} className="grid w-fit grid-cols-3 gap-1">
      {tileIds.map((id, i) => (
        <FieldCell key={id} id={id} metric={metric} value={values[i] ?? null} ratio={showRatio && i !== 4 && centre !== null && centre > 0 && values[i] != null ? values[i] / centre : null} level={values[i] != null && span > 0 ? (values[i] - lo) / span : values[i] != null ? 0.5 : null} />
      ))}
    </div>
  )
}

function cellLabel(m: Messages, c: { name: string; value: number | null; text: string; ratioText: string | null; soft: boolean }): string {
  if (c.value === null) return m.review_field_cell_none({ name: c.name })
  if (c.ratioText === null) return m.review_plot_point({ name: c.name, value: c.text })
  const args = { name: c.name, value: c.text, ratio: c.ratioText }
  return c.soft ? m.review_field_cell_soft(args) : m.review_field_cell(args)
}

function FieldCell({ id, metric, value, ratio, level }: { id: TileId; metric: FieldMetric; value: number | null; ratio: number | null; level: number | null }) {
  const m = useMessages()
  const name = tileName(m, id)
  const text = valueText(value, metric)
  const ratioText = ratio === null ? null : formatDecimal(ratio, 2)
  const soft = metric === "fwhm" && ratio !== null && ratio >= SOFT_RATIO
  return (
    <div
      data-field-cell={id}
      data-soft={soft ? "" : undefined}
      aria-label={cellLabel(m, { name, value, text, ratioText, soft })}
      role="img"
      className={cn("flex size-24 flex-col items-center justify-center rounded-[3px] text-xs tabular-nums shadow-[inset_0_0_0_1px_var(--border)]", soft && "font-semibold")}
      style={level === null ? undefined : { backgroundColor: `color-mix(in oklab, var(--info) ${Math.round(10 + level * 50)}%, transparent)` }}
    >
      <span aria-hidden="true" className="text-foreground">
        {name}
      </span>
      <span aria-hidden="true" className="text-sm text-foreground">
        {text}
      </span>
      {ratioText !== null ? (
        <span aria-hidden="true" className={cn("text-foreground", soft && "text-warning")}>
          {soft ? m.review_field_soft({ ratio: ratioText }) : m.review_field_ratio({ ratio: ratioText })}
        </span>
      ) : null}
    </div>
  )
}
