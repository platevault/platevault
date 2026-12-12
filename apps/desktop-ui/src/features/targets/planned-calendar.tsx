/**
 * The Planned view's calendar (J29 S1, astro_plan-wht8p): the plan's nights
 * as one NightWeek, each night listing its planned windows in time order.
 *
 * - A line names the Target, the band the night was planned under (when a
 *   Moon-avoidance curve set it), with a Project its unmet goals ("2 short"),
 *   and the window in the site's time, over a bar that places the window
 *   inside the night's dark period.
 * - Under a Target's first line of a night, one row per filter gives that
 *   filter's own grade, windows and imaging time under its Moon-avoidance curve
 *   (J29 S2, PLAN-FR-02); under the night's lines, the night's imaging time,
 *   minutes two Targets share counted once.
 * - Each Planned Target keeps one chart colour on every night, by its place
 *   in the plan.
 * - A line opens the Target; its card (hover and keyboard focus) gives the
 *   window, the band, the peak altitude, the Moon separation and the site.
 */
import type { ReactNode } from "react"
import type { BandNight_Serialize, ObservingWindow_Serialize, PlanCalendarReview_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { KeyValueList } from "@/components/app/data"
import { darkPlacement, NightWeek, type WeekNight } from "@/components/domain/night-calendar"
import { gradeWord } from "@/components/domain/grade-badges"
import { siteTimeRange } from "@/components/domain/sky-lines"
import { formatHours } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

export interface PlannedLine {
  targetId: string
  designation: string
  window: ObservingWindow_Serialize
  /** The band the night was planned under, from the Target's Moon-avoidance curve. */
  band: string | null
  moonSeparationDeg: number | null
  /** The Target's place in the plan: its colour on every night. */
  colour: number
  /** How many of the scoping Project's goals for the Target are unmet; null without a Project. */
  gaps: number | null
  /**
   * Each filter's own windows and minutes that night under its Moon-avoidance
   * curve (J29 S2, PLAN-FR-02): on the Target's first line of the night only.
   */
  bands: BandNight_Serialize[]
}

export interface PlannedNight {
  night: string
  /** The night's dark period in UTC; null on a night never dark. */
  dark: { startUtc: string; endUtc: string } | null
  lines: PlannedLine[]
  /** The night's planned imaging time: its lines' windows merged, so shared minutes count once. */
  minutes: number
}

/**
 * The plan's nights in order, each with its windows in time order. With
 * `keep`, only those Targets' windows; `gaps` counts each Target's unmet
 * Project goals.
 */
export function plannedNights(review: PlanCalendarReview_Serialize, keep: ReadonlySet<string> | null = null, gaps: ReadonlyMap<string, number> = new Map()): PlannedNight[] {
  const colour = new Map(review.planned.map((t, i) => [t.targetId, i]))
  const separation = new Map(review.moonSeparations.map((s) => [s.key, s.moonSeparationDeg]))
  const nights = new Map<string, PlannedNight>()
  const bands = new Map<string, BandNight_Serialize[]>()
  for (const planned of review.bands ?? []) {
    for (const band of planned.nights) {
      const key = `${planned.targetId} ${band.night}`
      bands.set(key, [...(bands.get(key) ?? []), band])
    }
  }
  for (const n of review.nights) nights.set(n.night, { night: n.night, dark: n.darkness ? { startUtc: n.darkness.startUtc, endUtc: n.darkness.endUtc } : null, lines: [], minutes: 0 })
  for (const s of review.snapshots) {
    if (keep && !keep.has(s.targetId)) continue
    const bands = new Map(s.moonLimits.map((l) => [l.night, l.band]))
    for (const window of s.windows) {
      const night = nights.get(window.night) ?? { night: window.night, dark: null, lines: [], minutes: 0 }
      nights.set(window.night, night)
      night.lines.push({
        targetId: s.targetId,
        designation: s.designation,
        window,
        band: bands.get(window.night) ?? null,
        moonSeparationDeg: separation.get(window.key) ?? null,
        colour: colour.get(s.targetId) ?? 0,
        gaps: gaps.get(s.targetId) ?? null,
        bands: [],
      })
    }
  }
  const sorted = [...nights.values()].sort((a, b) => a.night.localeCompare(b.night))
  for (const n of sorted) {
    n.lines.sort((a, b) => a.window.startUtc.localeCompare(b.window.startUtc))
    n.minutes = unionMinutes(n.lines.map((l) => l.window))
    const shown = new Set<string>()
    for (const line of n.lines) {
      if (shown.has(line.targetId)) continue
      shown.add(line.targetId)
      line.bands = bands.get(`${line.targetId} ${n.night}`) ?? []
    }
  }
  return sorted
}

/**
 * The minutes `windows`, in start order, cover together: two Targets
 * sharing the same minutes count them once, since the night has them once.
 */
function unionMinutes(windows: readonly ObservingWindow_Serialize[]): number {
  let total = 0
  let end = Number.NEGATIVE_INFINITY
  for (const w of windows) {
    const start = Math.max(Date.parse(w.startUtc), end)
    const stop = Date.parse(w.endUtc)
    if (stop > start) total += stop - start
    end = Math.max(end, stop)
  }
  return Math.round(total / 60_000)
}

function bandValue(m: Messages, band: BandNight_Serialize): string {
  const grade = gradeWord(m, band.grade)
  if (band.windows.length === 0) return `${grade} · ${m.targets_planned_band_none()}`
  const ranges = band.windows.map((w) => siteTimeRange(w.startUtc, w.endUtc, w.timeZone)).join(", ")
  return `${grade} · ${ranges} · ${formatHours(band.clearMinutes * 60)}`
}

function lineCard(m: Messages, line: PlannedLine, range: string): ReactNode {
  const { window } = line
  const items: { label: string; value: ReactNode }[] = [{ label: m.targets_planned_windows(), value: `${range} · ${formatHours(window.durationMinutes * 60)}` }]
  if (line.band) items.push({ label: m.plan_calendar_band(), value: line.band })
  if (line.gaps !== null) items.push({ label: m.plan_goals(), value: gapsText(m, line.gaps) })
  items.push(
    { label: m.tonight_altitude(), value: window.peakAltitudeDeg === null ? "–" : m.plan_event_max_alt({ altitude: Math.round(window.peakAltitudeDeg) }) },
    { label: m.criteria_min_separation(), value: line.moonSeparationDeg === null ? "–" : m.plan_moon_away({ separation: Math.round(line.moonSeparationDeg) }) },
    { label: m.plan_reminders_site(), value: window.siteName },
  )
  return <KeyValueList items={items} />
}

function gapsText(m: Messages, gaps: number): string {
  return gaps > 0 ? m.plan_goals_short({ count: gaps }) : m.status_met()
}

export function PlannedCalendar({ label, nights, onOpenTarget }: { label: string; nights: PlannedNight[]; onOpenTarget: (targetId: string) => void }) {
  const m = useMessages()
  const week: WeekNight[] = nights.map((n) => ({
    night: n.night,
    total: n.lines.length > 0 ? m.targets_planned_night_total({ time: formatHours(n.minutes * 60) }) : null,
    lines: n.lines.map((line) => {
      const range = siteTimeRange(line.window.startUtc, line.window.endUtc, line.window.timeZone)
      return {
        id: line.window.key,
        name: line.designation,
        detail: [line.band, line.gaps === null ? null : gapsText(m, line.gaps)].filter(Boolean).join(" · ") || null,
        time: range,
        colour: line.colour,
        bar: n.dark ? darkPlacement(line.window, n.dark) : null,
        card: lineCard(m, line, range),
        onOpen: () => onOpenTarget(line.targetId),
        rows: line.bands.map((band) => ({ id: `${line.window.key}-${band.band}`, label: band.band, value: bandValue(m, band) })),
      }
    }),
  }))
  return <NightWeek label={label} nights={week} />
}
