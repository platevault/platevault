/**
 * The picker's linked sky coverage (066 VSEL-FR-07, J21 S7): each
 * suggestion's footprint, or its pointing as a dot, on the tangent plane
 * around the Target, north up and east left. The table stays primary: the
 * highlighted session is one id the table and this view share, so a click on
 * either highlights both. A session without a position is not drawn.
 */
import { useMessages } from "@/app/preferences"
import { cn } from "@/lib/utils"
import type { PickerRow } from "./session-picker-model"

const raDelta = (a: number, b: number) => ((((a - b) % 360) + 540) % 360) - 180
const cosDec = (dec: number) => Math.max(0.1, Math.cos((dec * Math.PI) / 180))

export interface PickerSkyProps {
  rows: readonly Pick<PickerRow, "sessionId" | "label" | "pointing" | "footprint">[]
  /** The Target's position; without it the view centres on the pointings. */
  centre: { ra: number; dec: number } | null
  selected: readonly string[]
  highlighted: string | null
  onHighlight: (sessionId: string) => void
}

export function PickerSky({ rows, centre, selected, highlighted, onHighlight }: PickerSkyProps) {
  const m = useMessages()
  const placed = rows.filter((r) => r.pointing !== null)
  if (placed.length === 0) return null
  const c0 = centre ?? { ra: placed[0]!.pointing!.ra, dec: placed.reduce((n, r) => n + r.pointing!.dec, 0) / placed.length }
  const project = (ra: number, dec: number) => ({ x: -raDelta(ra, c0.ra) * cosDec(c0.dec) * 100, y: -(dec - c0.dec) * 100 })
  const extent = placed.flatMap((r) => {
    const p = project(r.pointing!.ra, r.pointing!.dec)
    const half = r.footprint ? (Math.max(r.footprint.widthDeg, r.footprint.heightDeg) * 100) / 1.4 : 0
    return [p.x - half, p.x + half, p.y - half, p.y + half]
  })
  const xs = [...extent.filter((_, i) => i % 4 < 2), 0]
  const ys = [...extent.filter((_, i) => i % 4 >= 2), 0]
  const pad = Math.max(10, (Math.max(...xs) - Math.min(...xs) + Math.max(...ys) - Math.min(...ys)) * 0.08)
  const minX = Math.min(...xs) - pad
  const minY = Math.min(...ys) - pad
  const w = Math.max(...xs) + pad - minX
  const h = Math.max(...ys) + pad - minY
  const unit = Math.max(w, h) / 100
  return (
    <svg viewBox={`${minX} ${minY} ${w} ${h}`} className="h-72 w-full rounded-md bg-muted/40" role="group" aria-label={m.project_add_sky()} data-picker-sky="">
      {centre ? <path d={`M ${-unit * 3} 0 H ${unit * 3} M 0 ${-unit * 3} V ${unit * 3}`} strokeWidth={1} vectorEffect="non-scaling-stroke" className="stroke-muted-foreground" /> : null}
      {placed.map((r) => {
        const p = project(r.pointing!.ra, r.pointing!.dec)
        const on = highlighted === r.sessionId
        const picked = selected.includes(r.sessionId)
        const tone = on ? "stroke-primary fill-primary/20" : picked ? "stroke-info fill-info/10" : "stroke-muted-foreground fill-transparent"
        const select = () => onHighlight(r.sessionId)
        return (
          <g
            key={r.sessionId}
            role="button"
            tabIndex={0}
            aria-label={r.label}
            aria-pressed={on}
            data-footprint={r.sessionId}
            className="cursor-pointer outline-none focus-visible:[&>*]:stroke-ring"
            onClick={select}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault()
                select()
              }
            }}
          >
            {r.footprint ? (
              <rect
                x={p.x - (r.footprint.widthDeg * 100) / 2}
                y={p.y - (r.footprint.heightDeg * 100) / 2}
                width={r.footprint.widthDeg * 100}
                height={r.footprint.heightDeg * 100}
                transform={`rotate(${-r.footprint.angleDeg} ${p.x} ${p.y})`}
                strokeWidth={on ? 2.5 : 1.5}
                vectorEffect="non-scaling-stroke"
                className={tone}
              />
            ) : (
              <circle cx={p.x} cy={p.y} r={unit * (on ? 1.8 : 1.3)} strokeWidth={1.5} vectorEffect="non-scaling-stroke" className={cn(tone, on ? "fill-primary" : picked ? "fill-info" : "fill-muted-foreground")} />
            )}
          </g>
        )
      })}
    </svg>
  )
}
