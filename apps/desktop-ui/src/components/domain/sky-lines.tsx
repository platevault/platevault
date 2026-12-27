/**
 * Night visuals (L2-domain, plan §3.3): the Moon line, the darkness line and
 * the altitude sparkline of one night at one site. They take plain data, so
 * Home, Targets and a Target page can show the same night: the times read in the site's time zone, and every value names its
 * basis through the zone abbreviation.
 */
import { Ban, Moon } from "lucide-react"
import { useId, useState } from "react"
import type { MoonPenaltySeries, MoonPhase, NightMoon_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import { formatTime, zoneAbbreviation } from "@/lib/format"
import { type MessageRef, type Messages, msg, say } from "@/lib/i18n"
import { cn } from "@/lib/utils"
import { formatMultiplier, MOON_LIMITS, type MoonLimits, type PenaltySample, penaltyOf, rampColour, summarise } from "./moon-penalty"

/** The Moon on one night at one site. */
export interface MoonTonight {
  /** Illuminated fraction at the middle of the night, 0-100; null when the library could not compute it. */
  illuminationPct: number | null
  /** The phase name: Waxing crescent, Full Moon, … */
  phase: MessageRef
  /** Rise and set during the night (local noon to noon); null when it does not rise or set then. */
  rise: string | null
  set: string | null
}

/** Astronomical (or the site's) darkness window of a night; null when the Sun never gets low enough. */
export type Darkness = { start: string; end: string } | null

const PHASE: Record<MoonPhase, MessageRef> = {
  new: msg("tonight_moon_phase_new"),
  waxing_crescent: msg("tonight_moon_phase_waxing_crescent"),
  first_quarter: msg("tonight_moon_phase_first_quarter"),
  waxing_gibbous: msg("tonight_moon_phase_waxing_gibbous"),
  full: msg("tonight_moon_phase_full"),
  waning_gibbous: msg("tonight_moon_phase_waning_gibbous"),
  last_quarter: msg("tonight_moon_phase_last_quarter"),
  waning_crescent: msg("tonight_moon_phase_waning_crescent"),
}

/** The library's Moon of a night in the shape MoonLine takes. */
export function moonOf(moon: NightMoon_Serialize): MoonTonight {
  return { illuminationPct: moon.illumination === null ? null : Math.round(moon.illumination * 100), phase: PHASE[moon.phase], rise: moon.riseUtc, set: moon.setUtc }
}

/** "21:40 CEST" in the site's zone. */
export function siteTime(iso: string, timeZone: string): string {
  return `${formatTime(iso, timeZone)} ${zoneAbbreviation(iso, timeZone)}`
}

/** "21:40-04:10 CEST" in the site's zone. */
export function siteTimeRange(start: string, end: string, timeZone: string): string {
  return `${formatTime(start, timeZone)}-${formatTime(end, timeZone)} ${zoneAbbreviation(end, timeZone)}`
}

/** An altitude in whole degrees with a true minus sign. */
function degrees(value: number): string {
  return String(Math.round(value)).replace("-", "−")
}

/** The Moon, once, for a toolbar: illumination, phase, rise and set on the night (PLAN-TGT-FR-07). It wraps inside its container, never past it. `bare` drops its own name where a label beside it already says Moon. */
export function MoonLine({ moon, timeZone, className, bare = false }: { moon: MoonTonight; timeZone: string; className?: string; bare?: boolean }) {
  const m = useMessages()
  const parts = [
    ...(moon.illuminationPct === null ? [] : [`${moon.illuminationPct}%`]),
    say(m, moon.phase),
    moon.rise ? m.tonight_moon_rises({ time: siteTime(moon.rise, timeZone) }) : m.tonight_moon_no_rise(),
    moon.set ? m.tonight_moon_sets({ time: siteTime(moon.set, timeZone) }) : m.tonight_moon_no_set(),
  ]
  return (
    <span className={cn("inline-flex min-w-0 max-w-full items-start gap-1.5 text-[0.75rem] text-muted-foreground tabular-nums", className)} data-moon>
      <Moon aria-hidden="true" className="mt-px size-3.5 shrink-0" />
      <span className="min-w-0 text-pretty">
        {bare ? null : <span className="text-foreground">{m.tonight_moon()}</span>} {parts.join(" · ")}
      </span>
    </span>
  )
}

/** "Dark 20:10-05:40 CEST": the night's darkness window at the site, or that it never gets dark. `bare` drops "Dark" where a label beside it already says it. */
export function DarkLine({ darkness, timeZone, className, bare = false }: { darkness: Darkness; timeZone: string; className?: string; bare?: boolean }) {
  const m = useMessages()
  return (
    <span className={cn("text-[0.75rem] text-muted-foreground tabular-nums", className)} data-dark>
      {bare ? null : <span className="text-foreground">{m.plan_dark()}</span>} {darkness ? siteTimeRange(darkness.start, darkness.end, timeZone) : m.plan_dark_none()}
    </span>
  )
}

/** The night's sample grid the sparkline draws: 10-minute samples, and the index range from sunset to sunrise. */
export interface SparkNight {
  samples: readonly { ms: number }[]
  from: number
  to: number
}

/** One position on the night: its altitude at every sample, its peak in darkness and its best window. */
export interface SparkSky {
  altitudes: readonly number[]
  /** Peak altitude in darkness and when; null without darkness. */
  peakDeg: number | null
  peakAt: string | null
  /** The best window; null when the night has none, absent when the read does not say where it falls. */
  best?: { start: string; end: string } | null
}

/** "Max 81° at 22:40 · window 20:10-02:30 CEST": the sparkline's tooltip and accessible name, one string. */
function altitudeFacts(m: Messages, sky: SparkSky, timeZone: string): string {
  if (sky.peakDeg === null || sky.peakAt === null) return m.tonight_no_darkness()
  const altitude = degrees(sky.peakDeg)
  if (sky.best === undefined) return m.tonight_spark_peak({ altitude, time: siteTime(sky.peakAt, timeZone) })
  if (!sky.best) return m.tonight_spark_no_window({ altitude, time: siteTime(sky.peakAt, timeZone) })
  return m.tonight_spark_window({ altitude, time: formatTime(sky.peakAt, timeZone), window: siteTimeRange(sky.best.start, sky.best.end, timeZone) })
}

export interface AltitudeSparkProps {
  night: SparkNight
  sky: SparkSky
  /** The darkness window, shaded. */
  darkness: Darkness
  /** The altitude limit of the planning criteria, dashed. */
  minAltitudeDeg: number
  timeZone: string
}

/**
 * The altitude cell (P-PLAN2): a sparkline of the position's altitude from
 * sunset to sunrise, its dark window shaded, its best window marked and the
 * altitude limit dashed, beside the peak in darkness. The tooltip and the
 * accessible name state the same facts.
 */
export function AltitudeSpark({ night, sky, darkness, minAltitudeDeg, timeZone }: AltitudeSparkProps) {
  const m = useMessages()
  const facts = altitudeFacts(m, sky, timeZone)
  const span = night.to - night.from + 1
  const startMs = night.samples[night.from]?.ms ?? 0
  const stepMs = (night.samples[1]?.ms ?? 1) - (night.samples[0]?.ms ?? 0) || 1
  const x = (iso: string) => Math.max(0, Math.min(span, (Date.parse(iso) - startMs) / stepMs))
  const y = (alt: number) => 100 - (Math.max(0, Math.min(90, alt)) / 90) * 100
  const curve = sky.altitudes
    .slice(night.from, night.to + 1)
    .map((alt, i) => `${i + 0.5},${y(alt)}`)
    .join(" ")
  const limitY = y(minAltitudeDeg)
  return (
    <Tooltip>
      <TooltipTrigger render={<span role="img" aria-label={facts} data-altitude-spark className="inline-flex items-center gap-1 align-middle" />}>
        <svg aria-hidden="true" viewBox={`0 0 ${span} 100`} preserveAspectRatio="none" className="h-5 w-[4.5rem] shrink-0 rounded-[2px] bg-foreground/[0.04]">
          {darkness ? <rect x={x(darkness.start)} y={0} width={x(darkness.end) - x(darkness.start)} height={100} fill="var(--foreground)" fillOpacity={0.1} /> : null}
          <line x1={0} x2={span} y1={limitY} y2={limitY} stroke="var(--muted-foreground)" strokeOpacity={0.6} strokeDasharray="2 2" vectorEffect="non-scaling-stroke" />
          {sky.best ? (
            <>
              <rect x={x(sky.best.start)} y={0} width={Math.max(0.5, x(sky.best.end) - x(sky.best.start))} height={100} fill="var(--primary)" fillOpacity={0.22} />
              <rect x={x(sky.best.start)} y={84} width={Math.max(0.5, x(sky.best.end) - x(sky.best.start))} height={16} fill="var(--primary)" />
            </>
          ) : null}
          <polyline points={curve} fill="none" stroke="var(--link)" strokeWidth={1.25} strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
        </svg>
        <span aria-hidden="true" className="w-7 text-right text-xs tabular-nums">
          {sky.peakDeg === null ? "–" : `${degrees(sky.peakDeg)}°`}
        </span>
      </TooltipTrigger>
      <TooltipContent>{facts}</TooltipContent>
    </Tooltip>
  )
}

/** "2.2x" in its ramp colour; a hard stop reads "Not possible 18x" with an icon, so colour is never the only cue. */
export function MoonMultiplier({ penalty, limits, className }: { penalty: Pick<PenaltySample, "multiplier" | "hardStop">; limits: MoonLimits; className?: string }) {
  const m = useMessages()
  const text = formatMultiplier(penalty.multiplier)
  if (penalty.hardStop)
    return (
      <span data-moon-multiplier data-hard-stop className={cn("inline-flex items-center gap-1 text-xs tabular-nums", className)}>
        <Ban role="img" aria-label={m.moon_penalty_not_possible()} className="size-3 shrink-0" />
        <span aria-hidden="true">{m.moon_penalty_not_possible()}</span> {text}
      </span>
    )
  return (
    <span data-moon-multiplier className={cn("text-xs font-medium tabular-nums", className)} style={{ color: rampColour(penalty.multiplier, limits) }}>
      {text}
    </span>
  )
}

/** The ramp and the hard stop's limits, in words from the registry's values. */
export function MoonPenaltyLegend({ limits, className }: { limits: MoonLimits; className?: string }) {
  const m = useMessages()
  return (
    <span data-moon-legend className={cn("text-[0.75rem] text-muted-foreground tabular-nums", className)}>
      {m.moon_penalty_legend({ good: limits.good, failing: limits.failing, notPossible: limits.notPossible, separation: limits.notPossibleSeparationDeg })}
    </span>
  )
}

const STRIP_H = 6

function cellTip(m: Messages, c: PenaltySample, ms: number, timeZone: string): string {
  const facts = { time: formatTime(new Date(ms).toISOString(), timeZone), multiplier: formatMultiplier(c.multiplier), separation: c.separationDeg === null ? "–" : degrees(c.separationDeg), altitude: c.altitudeDeg === null ? "–" : degrees(c.altitudeDeg) }
  const tip = c.hardStop ? m.moon_penalty_tip_hard_stop(facts) : m.moon_penalty_tip(facts)
  return c.assumed ? m.moon_penalty_tip_assumed({ tip }) : tip
}

/**
 * The Moon penalty strip: one cell per night sample on the altitude graph's x
 * scale, 6 px high, each filled from the colour ramp; a not-possible cell is
 * cross-hatched on a neutral fill. The worst `M` stands beside it as text. The
 * tooltip follows the pointer cell; the accessible name gives worst, best,
 * median and the share of dark time that is not possible.
 */
export function MoonPenaltyStrip({ night, penalties, darkness, limits, timeZone }: { night: SparkNight; penalties: readonly PenaltySample[]; darkness: Darkness; limits: MoonLimits; timeZone: string }) {
  const m = useMessages()
  const patternId = useId()
  const [hover, setHover] = useState<number | null>(null)
  const span = night.to - night.from + 1
  const cells = penalties.slice(night.from, night.to + 1)
  const inDark = (i: number) => {
    if (!darkness) return true
    const ms = night.samples[night.from + i]?.ms ?? 0
    return ms >= Date.parse(darkness.start) && ms <= Date.parse(darkness.end)
  }
  const dark = cells.filter((_, i) => inDark(i))
  const summary = summarise(dark)
  if (!summary) return null
  const label = m.moon_penalty_aria({ worst: formatMultiplier(summary.worst), best: formatMultiplier(summary.best), median: formatMultiplier(summary.median), share: Math.round(summary.notPossibleShare * 100) })
  const at = hover === null ? undefined : cells[hover]
  const tip = at && hover !== null ? cellTip(m, at, night.samples[night.from + hover]?.ms ?? 0, timeZone) : label
  const worst = dark.reduce((a, b) => (b.multiplier > a.multiplier ? b : a))
  return (
    <span className="inline-flex items-center gap-1 align-middle" data-moon-penalty-strip>
      <Tooltip>
        <TooltipTrigger
          render={
            <span
              role="img"
              aria-label={label}
              className="inline-flex"
              onPointerMove={(e) => {
                const box = e.currentTarget.getBoundingClientRect()
                setHover(Math.max(0, Math.min(span - 1, Math.floor(((e.clientX - box.left) / (box.width || 1)) * span))))
              }}
              onPointerLeave={() => setHover(null)}
            />
          }
        >
          <svg aria-hidden="true" viewBox={`0 0 ${span} ${STRIP_H}`} preserveAspectRatio="none" className="h-1.5 w-[4.5rem] shrink-0 rounded-[1px]">
            <defs>
              <pattern id={patternId} width={1} height={STRIP_H} patternUnits="userSpaceOnUse">
                <path d="M0 0L1 6M1 0L0 6" stroke="var(--foreground)" strokeWidth={1} vectorEffect="non-scaling-stroke" />
              </pattern>
            </defs>
            {cells.map((c, i) => (
              <g key={night.samples[night.from + i]?.ms ?? i}>
                <rect x={i} width={1} height={STRIP_H} fill={c.hardStop ? "var(--moon-impossible)" : rampColour(c.multiplier, limits)} />
                {c.hardStop ? <rect x={i} width={1} height={STRIP_H} fill={`url(#${patternId})`} data-cross-hatch /> : null}
              </g>
            ))}
          </svg>
        </TooltipTrigger>
        <TooltipContent>{tip}</TooltipContent>
      </Tooltip>
      <MoonMultiplier penalty={worst} limits={limits} />
    </span>
  )
}

/**
 * A wire series drawn as the strip with its multiplier beside it; with
 * `costs`, the sentence "costs 1.8x tonight" follows (not for a hard stop,
 * whose number already reads "Not possible"). Nothing without samples.
 */
export function MoonPenaltyNight({ series, darkness, timeZone, costs = false }: { series: MoonPenaltySeries | null; darkness: Darkness; timeZone: string; costs?: boolean }) {
  const m = useMessages()
  const drawn = penaltyOf(series)
  if (!drawn) return null
  const worst = summarise(drawn.penalties.filter((_, i) => !darkness || (Date.parse(darkness.start) <= drawn.night.samples[i]!.ms && drawn.night.samples[i]!.ms <= Date.parse(darkness.end))))
  const hard = drawn.penalties.some((p) => p.hardStop)
  return (
    <span className="inline-flex flex-wrap items-center gap-x-2">
      <MoonPenaltyStrip night={drawn.night} penalties={drawn.penalties} darkness={darkness} limits={MOON_LIMITS} timeZone={timeZone} />
      {costs && worst && !hard ? <span className="text-xs">{m.moon_penalty_costs({ multiplier: formatMultiplier(worst.worst) })}</span> : null}
    </span>
  )
}
