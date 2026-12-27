/**
 * The Moon exposure penalty as the UI reads it (spec 047 FR-022, bead
 * astro_plan-p274p): one multiplier `M` per night sample, a continuous colour
 * ramp between the registry's stops, and the numbers the strip's accessible
 * name states. The limits come from the bindings' `MOON_PENALTY_THRESHOLDS`
 * and are passed in; nothing here holds a copy.
 */
import { MOON_PENALTY_THRESHOLDS, type MoonPenaltySeries } from "@/api/ipc"
import type { SparkNight } from "./sky-lines"

export type MoonLimits = { -readonly [K in keyof typeof MOON_PENALTY_THRESHOLDS]: number }

/** The penalty of one night sample, in the library's units. */
export interface PenaltySample {
  /** `M`, 1 or more. */
  multiplier: number
  /** Not possible: `M` above the limit or the Moon closer than the floor separation. */
  hardStop: boolean
  /** The site's darkness is the library's assumed class. */
  assumed: boolean
  /** Moon to Target separation, degrees; null when the library did not say. */
  separationDeg: number | null
  /** The Target's altitude, degrees; null when the library did not say. */
  altitudeDeg: number | null
}

/** `M` as text with one decimal and an `x`: "2.2x". */
export function formatMultiplier(multiplier: number): string {
  return `${multiplier >= 10 ? Math.round(multiplier) : multiplier.toFixed(1)}x`
}

/**
 * The ramp colour of `M`: the low anchor at 1x, the mid anchor at `good`, the
 * high anchor from `failing` up, mixed linearly in between. The anchors are
 * theme tokens, so each theme's own contrast applies.
 */
export function rampColour(multiplier: number, limits: Pick<MoonLimits, "good" | "failing">): string {
  const pct = (value: number) => `${Math.round(Math.min(1, Math.max(0, value)) * 100)}%`
  if (multiplier <= limits.good) return `color-mix(in oklab, var(--moon-ramp-mid) ${pct((multiplier - 1) / (limits.good - 1))}, var(--moon-ramp-low))`
  return `color-mix(in oklab, var(--moon-ramp-high) ${pct((multiplier - limits.good) / (limits.failing - limits.good))}, var(--moon-ramp-mid))`
}

/** Worst, best and median `M` of `samples`, and the share of them that are not possible; null for none. */
export function summarise(samples: readonly PenaltySample[]) {
  if (samples.length === 0) return null
  const sorted = samples.map((s) => s.multiplier).sort((a, b) => a - b)
  const mid = sorted.length >> 1
  return {
    best: sorted[0]!,
    worst: sorted[sorted.length - 1]!,
    median: sorted.length % 2 ? sorted[mid]! : (sorted[mid - 1]! + sorted[mid]!) / 2,
    notPossibleShare: samples.filter((s) => s.hardStop).length / samples.length,
  }
}

/** The registry's limits as the components take them. */
export const MOON_LIMITS: MoonLimits = { ...MOON_PENALTY_THRESHOLDS }

/** A wire series as the strip's night grid and samples; null for none, so a row without a position draws nothing. */
export function penaltyOf(series: MoonPenaltySeries | null): { night: SparkNight; penalties: PenaltySample[] } | null {
  if (!series || series.samples.length === 0) return null
  const start = Date.parse(series.nightStartUtc)
  const count = series.samples.length
  const step = count > 1 ? (Date.parse(series.nightEndUtc) - start) / (count - 1) : 0
  return { night: { samples: series.samples.map((_, i) => ({ ms: start + i * step })), from: 0, to: count - 1 }, penalties: series.samples }
}
