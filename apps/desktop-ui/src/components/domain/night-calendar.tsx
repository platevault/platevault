/**
 * NightCalendar (L2-domain, decision C8): the nights ahead at a site, one
 * week per row, starting on the locale's first day of the current week.
 * Each night shows its date, the Moon's phase, the hours of darkness, the
 * goals it suits and the Targets planned for it.
 *
 * - Grid: the WAI-ARIA grid pattern NightPicker's month grid follows. One
 *   Tab stop; the arrow keys move a night or a week, Home and End to the
 *   week's ends. Nights before `today` show their date only and take no
 *   focus.
 * - Each night is a link to its place (Targets set to that night), wrapped
 *   in a `Preview`: the card opens on hover and on keyboard focus, stays
 *   open while the pointer is over it, and Escape closes it (WCAG 1.4.13).
 *   The card holds no controls, so it takes no focus and traps none; the
 *   link is the way in.
 * - A legend under the grid names the four figures, so the cells need no
 *   tooltips.
 *
 * NightWeek (astro_plan-wht8p) is the same calendar for a plan: a run of
 * nights side by side, one column each, every column listing its lines (a
 * Target's window on the Planned view) in the NightCalendar cell's frame.
 * Each line shows its colour beside its name, so colour is never the only
 * cue, its detail and time, and a bar placing it inside the night's dark
 * period; hover and focus open its card. Columns keep a minimum width, so
 * a narrow window scrolls sideways and never folds the nights (Q35).
 */
import { Link } from "@tanstack/react-router"
import { CalendarCheck, Clock, Goal } from "lucide-react"
import { type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react"
import { useMessages } from "@/app/preferences"
import type { StepLink } from "@/components/app/contracts"
import { Preview } from "@/components/app/previews"
import { formatCount, formatHours } from "@/lib/format"
import { getLocale, type Messages, say } from "@/lib/i18n"
import { cn } from "@/lib/utils"
import { dayInWeek, startOfWeek, WEEK_START, type WeekStart } from "@/lib/week"
import type { MoonTonight } from "./sky-lines"

export interface CalendarNight {
  /** `YYYY-MM-DD`. */
  night: string
  moon: MoonTonight
  /** The Moon grows from this night to the next: its lit limb is on the right. */
  waxing: boolean
  /** Seconds of darkness at the site; null when it never gets dark. */
  darkS: number | null
  /** Unfinished goals the night suits. */
  goals: number
  /** Targets on the night's plan; null while the plan cannot be read, shown as "–", never as 0. */
  planned: number | null
  /** Where the night leads: Targets set to it. */
  link: StepLink
  /** The card's body: the dark window, the Moon, the goals it suits and rules out, the plan. */
  card: ReactNode
}

export interface NightCalendarProps {
  /** Names the grid: "Next 5 weeks". */
  label: string
  /** Tonight at the site: marked, and the night that holds the Tab stop first. */
  today: string
  /** The nights from `today` on, in order. The grid ends with the week of the last one. */
  nights: CalendarNight[]
}

const DAY_MS = 86_400_000

function shift(night: string, days: number): string {
  return new Date(Date.parse(`${night}T00:00:00Z`) + days * DAY_MS).toISOString().slice(0, 10)
}

/** Whole weeks from the start of `today`'s week through the week of `last`. */
function gridWeeks(today: string, last: string, weekStart: WeekStart): string[][] {
  const weeks: string[][] = []
  let night = startOfWeek(today, weekStart)
  while (night <= last) {
    const week: string[] = []
    for (let i = 0; i < 7; i += 1) {
      week.push(night)
      night = shift(night, 1)
    }
    weeks.push(week)
  }
  return weeks
}

const KEYS: Record<string, (night: string, weekStart: WeekStart) => string> = {
  ArrowLeft: (n) => shift(n, -1),
  ArrowRight: (n) => shift(n, 1),
  ArrowUp: (n) => shift(n, -7),
  ArrowDown: (n) => shift(n, 7),
  Home: (n, s) => startOfWeek(n, s),
  End: (n, s) => shift(n, 6 - dayInWeek(n, s)),
}

function dateFormat(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(getLocale(), { ...options, timeZone: "UTC" })
}

const atNoon = (night: string) => new Date(`${night}T12:00:00Z`)

/** "Moon 40% Waxing gibbous", or the phase alone when the illumination is unknown. */
export function moonPhrase(m: Messages, moon: MoonTonight): string {
  const phase = say(m, moon.phase)
  return moon.illuminationPct === null ? m.calendar_moon_phase({ phase }) : m.calendar_moon({ illumination: moon.illuminationPct, phase })
}

/** The night's figures as one sentence: the link's accessible name. */
function nightName(m: Messages, n: CalendarNight, date: string): string {
  return m.calendar_night_name({
    date,
    moon: moonPhrase(m, n.moon),
    dark: n.darkS === null ? m.calendar_never_dark() : m.calendar_dark({ time: formatHours(n.darkS) }),
    goals: m.calendar_goals_suit({ count: n.goals, n: formatCount(n.goals) }),
    plan: n.planned === null ? m.calendar_plan_unknown() : m.calendar_planned({ count: n.planned, n: formatCount(n.planned) }),
  })
}

/** A calendar cell's frame: the size, padding and type every night shares. */
const CELL = "min-h-16 rounded-md p-1.5 text-xs tabular-nums"

interface CalendarFrameProps {
  label: string
  /** The nights, one array per row; every row has the same length. */
  rows: string[][]
  /** Each row's column template, a Tailwind `grid-cols-*` class. */
  columns: string
  /** A column's heading from the first row's night: its visible text and its accessible name. */
  header: (night: string) => { text: string; name: string }
  cell: (night: string) => ReactNode
  /**
   * With a key handler the frame is a WAI-ARIA grid that owns the arrow keys
   * (NightCalendar); without one it is a table whose cells hold ordinary
   * controls (NightWeek).
   */
  onKeyDown?: (event: KeyboardEvent<HTMLDivElement>) => void
  frameRef?: RefObject<HTMLDivElement | null>
  style?: CSSProperties
}

/** The calendar grid NightCalendar and NightWeek share: a header row of nights, then one row per run of nights. */
function CalendarFrame({ label, rows, columns, header, cell, onKeyDown, frameRef, style }: CalendarFrameProps) {
  const grid = onKeyDown !== undefined
  return (
    <div ref={frameRef} role={grid ? "grid" : "table"} aria-label={label} onKeyDown={onKeyDown} className="grid gap-1" style={style}>
      <div role="row" className={cn("grid gap-1", columns)}>
        {rows[0]!.map((night) => {
          const { text, name } = header(night)
          return (
            <span key={night} role="columnheader" aria-label={name} className="truncate text-center text-xs text-muted-foreground">
              {text}
            </span>
          )
        })}
      </div>
      {rows.map((row) => (
        <div key={row[0]} role="row" className={cn("grid gap-1", columns)}>
          {row.map((night) => (
            <span key={night} role={grid ? "gridcell" : "cell"} className="flex min-w-0 flex-col">
              {cell(night)}
            </span>
          ))}
        </div>
      ))}
    </div>
  )
}

export function NightCalendar({ label, today, nights }: NightCalendarProps) {
  const m = useMessages()
  const weekStart = WEEK_START[getLocale()]
  const byNight = useMemo(() => new Map(nights.map((n) => [n.night, n])), [nights])
  const last = nights.at(-1)?.night ?? today
  const weeks = useMemo(() => gridWeeks(today, last, weekStart), [today, last, weekStart])
  const [focus, setFocus] = useState(today)
  const current = byNight.has(focus) ? focus : today
  const grid = useRef<HTMLDivElement>(null)
  const moved = useRef(false)
  const weekday = dateFormat({ weekday: "short" })
  const weekdayLong = dateFormat({ weekday: "long" })
  const full = dateFormat({ weekday: "long", day: "numeric", month: "long" })

  useEffect(() => {
    if (!moved.current) return
    moved.current = false
    grid.current?.querySelector<HTMLElement>(`[data-night="${current}"]`)?.focus()
  }, [current])

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const next = KEYS[event.key]
    if (!next) return
    event.preventDefault()
    const target = next(current, weekStart)
    moved.current = true
    setFocus(target < today ? today : target > last ? last : target)
  }

  if (weeks.length === 0) return null
  return (
    <div className="grid gap-2" data-night-calendar="">
      <CalendarFrame
        label={label}
        rows={weeks}
        frameRef={grid}
        onKeyDown={onKeyDown}
        columns="grid-cols-7"
        header={(night) => ({ text: weekday.format(atNoon(night)), name: weekdayLong.format(atNoon(night)) })}
        cell={(night) => {
          const entry = byNight.get(night)
          const day = Number(night.slice(8, 10))
          if (!entry) return <span className={cn(CELL, "flex items-start text-muted-foreground")}>{day}</span>
          const date = full.format(atNoon(night))
          const trigger = (
            <Link
              to={entry.link.to as never}
              params={entry.link.params as never}
              search={entry.link.search as never}
              data-night={night}
              tabIndex={night === current ? 0 : -1}
              aria-label={nightName(m, entry, date)}
              aria-current={night === today ? "date" : undefined}
              onFocus={() => setFocus(night)}
              className={cn(CELL, "flex min-w-0 flex-col gap-0.5 border transition-colors hover:bg-muted", night === today ? "border-ring" : "border-border")}
            >
              <span className="flex items-center justify-between gap-1">
                <span className="font-medium">{day}</span>
                <MoonPhase illuminationPct={entry.moon.illuminationPct} waxing={entry.waxing} />
              </span>
              <span className="flex min-w-0 items-center gap-0.5 text-muted-foreground">
                <Clock aria-hidden="true" className="size-3 shrink-0" />
                <span className="truncate">{entry.darkS === null ? "–" : formatHours(entry.darkS)}</span>
              </span>
              <span className="flex flex-wrap items-center gap-x-1.5">
                <Figure icon={Goal} value={entry.goals} />
                <Figure icon={CalendarCheck} value={entry.planned} />
              </span>
            </Link>
          )
          return (
            <Preview trigger={trigger} title={date}>
              {entry.card}
            </Preview>
          )
        }}
      />
      <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground" data-calendar-legend="">
        <span className="inline-flex items-center gap-1">
          <MoonPhase illuminationPct={50} waxing />
          {m.calendar_legend_moon()}
        </span>
        <span className="inline-flex items-center gap-1">
          <Clock aria-hidden="true" className="size-3" />
          {m.calendar_legend_dark()}
        </span>
        <span className="inline-flex items-center gap-1">
          <Goal aria-hidden="true" className="size-3" />
          {m.calendar_legend_goals()}
        </span>
        <span className="inline-flex items-center gap-1">
          <CalendarCheck aria-hidden="true" className="size-3" />
          {m.calendar_legend_planned()}
        </span>
      </p>
    </div>
  )
}

/** A figure, or "–" when it is not known: unknown never reads as 0. */
function Figure({ icon: Icon, value }: { icon: typeof Goal; value: number | null }) {
  return (
    <span className={cn("inline-flex items-center gap-0.5", (value === null || value === 0) && "text-muted-foreground")}>
      <Icon aria-hidden="true" className="size-3" />
      {value === null ? "–" : formatCount(value)}
    </span>
  )
}

/**
 * The Moon's phase as a glyph: the disk, with its lit part from the
 * illuminated fraction, on the right while waxing. Decorative: the night's
 * accessible name says the phase. Without a known fraction it draws nothing,
 * so an unknown Moon never reads as a new one.
 */
export function MoonPhase({ illuminationPct, waxing }: { illuminationPct: number | null; waxing: boolean }) {
  if (illuminationPct === null) return null
  const r = 6
  const lit = Math.min(1, Math.max(0, illuminationPct / 100))
  // The terminator is a half-ellipse; its width shrinks to 0 at the quarters.
  const rx = Math.abs(1 - 2 * lit) * r
  const limb = waxing ? 1 : 0
  const terminator = lit < 0.5 ? 1 - limb : limb
  return (
    <svg aria-hidden="true" viewBox="-7 -7 14 14" className="size-3.5 shrink-0" data-moon-phase="">
      <circle r={r} className="fill-muted stroke-muted-foreground" strokeWidth={1} />
      {lit > 0.01 ? <path d={`M 0 ${-r} A ${r} ${r} 0 0 ${limb} 0 ${r} A ${rx} ${r} 0 0 ${terminator} 0 ${-r} Z`} className="fill-muted-foreground" /> : null}
    </svg>
  )
}

/**
 * The chart palette for NightWeek's lines: a line's colour is its index here.
 * Only the chart entries that reach 3:1 against the cell and the bar's track
 * in the light and dark themes (scripts/contrast-pairs.test.mjs); the name
 * beside each colour tells two lines apart when they share one.
 */
export const WEEK_COLOURS = ["bg-chart-1", "bg-chart-3", "bg-chart-5"] as const

export interface WeekLine {
  /** Unique in the week. */
  id: string
  name: string
  /** Beside the name: a band. */
  detail: string | null
  /** The time range, in the site's zone. */
  time: string
  /** Index into WEEK_COLOURS: keep it per thing, so it reads the same on every night. */
  colour: number
  /** Where the line sits in the night's dark period, in percent of the track; null draws no bar. */
  bar: { left: number; width: number } | null
  card: ReactNode
  onOpen: () => void
  /** Rows under the bar, one per filter: its label and its value. */
  rows?: { id: string; label: string; value: string }[]
}

export interface WeekNight {
  /** `YYYY-MM-DD`. */
  night: string
  lines: WeekLine[]
  /** Under the night's lines: the night's total, when it has lines. */
  total?: string | null
}

/** Where `span` sits inside `dark`, in percent of the dark period, clipped to it. */
export function darkPlacement(span: { startUtc: string; endUtc: string }, dark: { startUtc: string; endUtc: string }): { left: number; width: number } {
  const start = Date.parse(dark.startUtc)
  const length = Date.parse(dark.endUtc) - start
  if (!(length > 0)) return { left: 0, width: 100 }
  const at = (iso: string) => Math.min(100, Math.max(0, ((Date.parse(iso) - start) / length) * 100))
  const left = at(span.startUtc)
  return { left, width: Math.max(at(span.endUtc) - left, 1) }
}

export function NightWeek({ label, nights }: { label: string; nights: WeekNight[] }) {
  const short = dateFormat({ weekday: "short", day: "numeric", month: "short" })
  const long = dateFormat({ weekday: "long", day: "numeric", month: "long" })
  if (nights.length === 0) return null
  const byNight = new Map(nights.map((n) => [n.night, n]))
  return (
    // A scrolling region takes focus, so the keyboard scrolls it too (WCAG 2.1.1).
    <section aria-label={label} tabIndex={0} data-night-week="" className="min-h-0 overflow-auto rounded-md focus-visible:outline-2 focus-visible:outline-ring">
      {/* 12rem keeps a readable name beside its band and time; narrower, the week scrolls instead. */}
      <div className="min-w-[calc(var(--week-nights)*12rem+(var(--week-nights)-1)*0.25rem)]" style={{ "--week-nights": nights.length } as CSSProperties}>
        <CalendarFrame
          label={label}
          rows={[nights.map((n) => n.night)]}
          columns="grid-cols-[repeat(var(--week-nights),minmax(0,1fr))]"
          header={(night) => ({ text: short.format(atNoon(night)), name: long.format(atNoon(night)) })}
          cell={(night) => (
            <div data-week-night={night} className="flex flex-1 flex-col">
              <ul data-week-cell="" className={cn(CELL, "flex flex-1 flex-col gap-1 border border-border")}>
                {byNight.get(night)!.lines.map((line) => (
                  <li key={line.id}>
                    <WeekLineButton line={line} />
                  </li>
                ))}
              </ul>
              {byNight.get(night)!.total ? (
                <p data-week-total="" className="px-1.5 pt-1 text-xs tabular-nums text-muted-foreground">
                  {byNight.get(night)!.total}
                </p>
              ) : null}
            </div>
          )}
        />
      </div>
    </section>
  )
}

function WeekLineButton({ line }: { line: WeekLine }) {
  const colour = WEEK_COLOURS[line.colour % WEEK_COLOURS.length]!
  const trigger = (
    <button type="button" onClick={line.onOpen} data-week-line={line.id} className="flex w-full min-w-0 flex-col gap-1 rounded-sm p-1 text-left hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring">
      <span className="flex min-w-0 items-center gap-1.5">
        <span aria-hidden="true" data-week-colour={colour} className={cn("size-2.5 shrink-0 rounded-full", colour)} />
        <span data-week-name="" className="min-w-0 truncate font-medium">
          {line.name}
        </span>
        {line.detail ? <span className="shrink-0 text-muted-foreground">{line.detail}</span> : null}
        <span data-week-time="" className="ms-auto shrink-0 text-muted-foreground">
          {line.time}
        </span>
      </span>
      {line.bar ? (
        <span aria-hidden="true" data-week-track="" className="relative block h-1.5 w-full rounded-full bg-muted">
          <span data-week-bar="" className={cn("absolute inset-y-0 rounded-full", colour)} style={{ left: `${line.bar.left}%`, width: `${line.bar.width}%` }} />
        </span>
      ) : null}
      {line.rows?.length ? (
        <span data-week-rows="" className="flex flex-col gap-0.5">
          {line.rows.map((row) => (
            <span key={row.id} data-week-row={row.id} className="flex min-w-0 items-center gap-1.5 text-muted-foreground">
              <span className="shrink-0 font-medium">{row.label}</span>{" "}
              <span className="ms-auto min-w-0 truncate text-end">{row.value}</span>
            </span>
          ))}
        </span>
      ) : null}
    </button>
  )
  return (
    <Preview trigger={trigger} title={line.name}>
      {line.card}
    </Preview>
  )
}
