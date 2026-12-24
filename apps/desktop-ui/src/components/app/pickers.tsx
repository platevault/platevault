/**
 * Pickers (L2, plan §3.3 P12): the night, the planning site, a site's
 * location and a Target.
 *
 * - NightPicker: ‹ · the night (a calendar popover) · › · Today. The arrows
 *   step a night, or a week with `weekStep`; `weekJumps` adds « » week
 *   steps beside night steps. One planning context, shared by Home and
 *   Targets.
 * - SitePicker: a Select of the saved sites with the default marked, plus
 *   "Manage sites…".
 * - SiteLocationField: latitude, longitude and elevation fields, which stay
 *   the source of truth, plus an OpenStreetMap map (decision C5), a place
 *   search (Nominatim) and "Use my location". The map loads no tile until
 *   Show map (installer privacy notice), and a place search runs only on
 *   Search or Enter (Nominatim's policy forbids autocomplete). Offline, or when tiles or the
 *   search fail, the map and the search give way to "Map unavailable"; the
 *   fields keep working.
 * - TargetPicker: a combobox over My targets, the catalogues and the online lookup.
 *   Picking a result performs its primary action at once (`onPick`); the
 *   host searches, so the picker shows whatever results and lookup state the
 *   host hands it.
 */
import { CalendarDays, ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight, LocateFixed } from "lucide-react"
import { type KeyboardEvent, lazy, Suspense, useEffect, useId, useMemo, useRef, useState } from "react"
import { useMessages } from "@/app/preferences"
import { roundCoordinate, validLatLon } from "@/components/domain/coordinates"
import { Button } from "@/components/ui/button"
import { Combobox, ComboboxCollection, ComboboxContent, ComboboxEmpty, ComboboxGroup, ComboboxInput, ComboboxItem, ComboboxLabel, ComboboxList } from "@/components/ui/combobox"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select"
import { Spinner } from "@/components/ui/spinner"
import { formatNight } from "@/lib/format"
import { getLocale } from "@/lib/i18n"
import { cn } from "@/lib/utils"
import { dayInWeek, shiftNight, startOfWeek, WEEK_START, type WeekStart } from "@/lib/week"
import { IconButton } from "./actions"
import { ActionError, Notice } from "./feedback"
import { Field, type FieldProps, NumberField } from "./fields"

// ---------------------------------------------------------------------------
// NightPicker
// ---------------------------------------------------------------------------

const monthOf = (night: string) => night.slice(0, 7)

function shiftMonth(night: string, months: number): string {
  const date = new Date(`${night.slice(0, 7)}-01T00:00:00Z`)
  date.setUTCMonth(date.getUTCMonth() + months)
  const day = Math.min(Number(night.slice(8, 10)), new Date(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0)).getUTCDate())
  date.setUTCDate(day)
  return date.toISOString().slice(0, 10)
}

/** The weeks of a month as nights, padded with the neighbouring months' days to whole weeks. */
function monthWeeks(month: string, weekStart: WeekStart): string[][] {
  let night = startOfWeek(`${month}-01`, weekStart)
  const weeks: string[][] = []
  do {
    const week: string[] = []
    for (let i = 0; i < 7; i += 1) {
      week.push(night)
      night = shiftNight(night, 1)
    }
    weeks.push(week)
  } while (monthOf(night) === month)
  return weeks
}

function dateFormat(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat(getLocale(), { ...options, timeZone: "UTC" })
}

const atNoon = (night: string) => new Date(`${night}T12:00:00Z`)

export interface NightPickerProps {
  /** The chosen night, `YYYY-MM-DD`. */
  value: string
  onChange: (night: string) => void
  /** Tonight at the planning site: where Today returns to. */
  today: string
  /** The earliest night to choose; defaults to `today`. */
  min?: string
  /** ‹ › step a week instead of a night. */
  weekStep?: boolean
  /** « before ‹ and » after › step a week, while ‹ › step a night (`weekStep` then has no effect). */
  weekJumps?: boolean
  disabled?: boolean
  /** Inside a Field: the control id and the label and description that name the group instead of "Night". */
  id?: string
  "aria-labelledby"?: string
  "aria-describedby"?: string
}

/** [«] ‹ · night · › [»] · Today, as one labelled group. Today stays in place (disabled) on tonight, so nothing moves. */
export function NightPicker({ value, onChange, today, min = today, weekStep = false, weekJumps = false, disabled = false, id, "aria-labelledby": labelledBy, "aria-describedby": describedBy }: NightPickerProps) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const byWeek = weekStep && !weekJumps
  const step = byWeek ? 7 : 1
  const choose = (night: string) => onChange(night < min ? min : night)
  return (
    <span role="group" id={id} aria-label={labelledBy ? undefined : m.tonight_night()} aria-labelledby={labelledBy} aria-describedby={describedBy} className="inline-flex items-center gap-0.5" data-night-picker>
      {weekJumps ? <IconButton label={m.picker_week_previous()} icon={ChevronsLeft} disabled={disabled || value <= min} onClick={() => choose(shiftNight(value, -7))} /> : null}
      <IconButton label={byWeek ? m.picker_week_previous() : m.targets_night_previous()} icon={ChevronLeft} disabled={disabled || value <= min} onClick={() => choose(shiftNight(value, -step))} />
      <Popover open={open} onOpenChange={setOpen}>
        {/* A fixed minimum width, so a shorter date never moves the › and Today buttons. */}
        <PopoverTrigger render={<Button variant="outline" size="sm" disabled={disabled} className="min-w-32 tabular-nums" />}>
          <CalendarDays aria-hidden="true" data-icon="inline-start" />
          {formatNight(value, true)}
        </PopoverTrigger>
        <PopoverContent align="center" className="w-auto" initialFocus={(): HTMLElement | true => document.querySelector<HTMLElement>("[data-calendar-grid] [tabindex='0']") ?? true}>
          <Calendar
            value={value}
            min={min}
            today={today}
            onChoose={(night) => {
              choose(night)
              setOpen(false)
            }}
          />
        </PopoverContent>
      </Popover>
      <IconButton label={byWeek ? m.picker_week_next() : m.targets_night_next()} icon={ChevronRight} disabled={disabled} onClick={() => choose(shiftNight(value, step))} />
      {weekJumps ? <IconButton label={m.picker_week_next()} icon={ChevronsRight} disabled={disabled} onClick={() => choose(shiftNight(value, 7))} /> : null}
      <Button variant="ghost" size="sm" disabled={disabled || value === today} onClick={() => onChange(today)}>
        {m.picker_today()}
      </Button>
    </span>
  )
}

const GRID_KEYS: Record<string, (night: string, weekStart: WeekStart) => string> = {
  ArrowLeft: (n) => shiftNight(n, -1),
  ArrowRight: (n) => shiftNight(n, 1),
  ArrowUp: (n) => shiftNight(n, -7),
  ArrowDown: (n) => shiftNight(n, 7),
  Home: (n, s) => startOfWeek(n, s),
  End: (n, s) => shiftNight(n, 6 - dayInWeek(n, s)),
  PageUp: (n) => shiftMonth(n, -1),
  PageDown: (n) => shiftMonth(n, 1),
}

/**
 * One month as a date grid (WAI-ARIA date picker pattern): one Tab stop, the
 * arrow keys move a day or a week, Home and End to the week's ends, Page Up
 * and Page Down a month; Enter or Space chooses. Nights before `min` are
 * disabled; tonight is marked.
 */
function Calendar({ value, min, today, onChoose }: { value: string; min: string; today: string; onChoose: (night: string) => void }) {
  const m = useMessages()
  const weekStart = WEEK_START[getLocale()]
  const [focus, setFocus] = useState(value < min ? min : value)
  const month = monthOf(focus)
  const grid = useRef<HTMLDivElement>(null)
  const moved = useRef(false)
  const weeks = useMemo(() => monthWeeks(month, weekStart), [month, weekStart])
  const title = dateFormat({ month: "long", year: "numeric" }).format(atNoon(`${month}-01`))
  const weekday = dateFormat({ weekday: "short" })
  const weekdayLong = dateFormat({ weekday: "long" })
  const full = dateFormat({ weekday: "long", day: "numeric", month: "long", year: "numeric" })

  useEffect(() => {
    if (!moved.current) return
    moved.current = false
    grid.current?.querySelector<HTMLElement>(`[data-night="${focus}"]`)?.focus()
  }, [focus])

  function move(night: string) {
    moved.current = true
    setFocus(night < min ? min : night)
  }
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const next = GRID_KEYS[event.key]
    if (!next) return
    event.preventDefault()
    move(next(focus, weekStart))
  }

  return (
    <div className="grid gap-2">
      <div className="flex items-center justify-between gap-2">
        <IconButton label={m.picker_month_previous()} icon={ChevronLeft} disabled={month <= monthOf(min)} onClick={() => move(shiftMonth(focus, -1))} />
        <span className="text-sm font-medium" aria-live="polite">
          {title}
        </span>
        <IconButton label={m.picker_month_next()} icon={ChevronRight} onClick={() => move(shiftMonth(focus, 1))} />
      </div>
      <div ref={grid} role="grid" aria-label={title} onKeyDown={onKeyDown} className="grid gap-0.5" data-calendar-grid>
        <div role="row" className="grid grid-cols-7 gap-0.5">
          {weeks[0]!.map((night) => (
            <span key={night} role="columnheader" aria-label={weekdayLong.format(atNoon(night))} className="flex h-6 items-center justify-center text-xs text-muted-foreground">
              {weekday.format(atNoon(night))}
            </span>
          ))}
        </div>
        {weeks.map((week) => (
          <div key={week[0]} role="row" className="grid grid-cols-7 gap-0.5">
            {week.map((night) => {
              const selected = night === value
              const outside = monthOf(night) !== month
              return (
                <span key={night} role="gridcell" aria-selected={selected}>
                  <Button
                    variant={selected ? "default" : night === today ? "outline" : "ghost"}
                    size="icon-sm"
                    tabIndex={night === focus ? 0 : -1}
                    disabled={night < min}
                    aria-label={full.format(atNoon(night))}
                    aria-current={night === today ? "date" : undefined}
                    data-night={night}
                    className={cn("tabular-nums", outside && !selected && "text-muted-foreground")}
                    onClick={() => onChoose(night)}
                    onFocus={() => setFocus(night)}
                  >
                    {Number(night.slice(8, 10))}
                  </Button>
                </span>
              )
            })}
          </div>
        ))}
      </div>
    </div>
  )
}

// ---------------------------------------------------------------------------
// SitePicker
// ---------------------------------------------------------------------------

/** The Select value of the "Manage sites…" entry; site ids never take it. */
const MANAGE = "__manage__"

export interface SitePickerProps {
  /** The chosen site's id; null, or an id no longer saved, reads "Choose a site". */
  value: string | null
  onChange: (siteId: string) => void
  sites: readonly { id: string; name: string }[]
  /** Marked "Default" in the list. */
  defaultSiteId: string | null
  /** Opens Settings › Observing sites. Without any site the picker is this one button. */
  onManage: () => void
  disabled?: boolean
}

export function SitePicker({ value, onChange, sites, defaultSiteId, onManage, disabled = false }: SitePickerProps) {
  const m = useMessages()
  if (sites.length === 0) {
    return (
      <Button variant="outline" size="sm" disabled={disabled} onClick={onManage}>
        {m.tonight_add_site()}
      </Button>
    )
  }
  const items = [...sites.map((site) => ({ value: site.id, label: site.name })), { value: MANAGE, label: m.picker_site_manage_ellipsis() }]
  const chosen = sites.some((site) => site.id === value) ? value : null
  return (
    <Select
      items={items}
      value={chosen}
      disabled={disabled}
      onValueChange={(next) => {
        if (next === MANAGE) onManage()
        else if (typeof next === "string") onChange(next)
      }}
    >
      <SelectTrigger size="sm" aria-label={m.plan_site()} className="w-44" data-site-picker>
        <SelectValue placeholder={m.picker_site_choose()} />
      </SelectTrigger>
      <SelectContent>
        {sites.map((site) => (
          <SelectItem key={site.id} value={site.id}>
            <span className="truncate">{site.name}</span>
            {site.id === defaultSiteId ? <span className="text-xs text-muted-foreground">{m.settings_default()}</span> : null}
          </SelectItem>
        ))}
        <SelectSeparator />
        <SelectItem value={MANAGE}>{m.picker_site_manage_ellipsis()}</SelectItem>
      </SelectContent>
    </Select>
  )
}

// ---------------------------------------------------------------------------
// SiteLocationField
// ---------------------------------------------------------------------------

export interface SiteLocation {
  latitude: number | null
  longitude: number | null
  /** Metres; optional for a site. */
  elevation: number | null
}

export interface SiteLocationFieldProps {
  value: SiteLocation
  onChange: (next: SiteLocation) => void
  /** The host's check per field, shown under it. */
  errors?: Partial<Record<keyof SiteLocation, string>>
  disabled?: boolean
  /** The map, the place search and "Use my location"; false keeps the fields only. */
  map?: boolean
  /** Whether the network is reachable; false shows "Map unavailable" without a request. Defaults to the browser's own state. */
  online?: boolean
  className?: string
}

/** Nominatim's usage policy: at most one request per second per application, so the limit is shared by every field. */
const PLACE_SEARCH_URL = "https://nominatim.openstreetmap.org/search"
const PLACE_INTERVAL_MS = 1000
const PLACE_MIN_QUERY = 3
let lastPlaceSearchAt = 0

const LazySiteMap = lazy(() => import("@/components/domain/site-map").then((module) => ({ default: module.SiteMap })))

function useOnline(override: boolean | undefined): boolean {
  const [online, setOnline] = useState(() => (typeof navigator === "undefined" ? true : navigator.onLine))
  useEffect(() => {
    const update = () => setOnline(navigator.onLine)
    window.addEventListener("online", update)
    window.addEventListener("offline", update)
    return () => {
      window.removeEventListener("online", update)
      window.removeEventListener("offline", update)
    }
  }, [])
  return override ?? online
}

/** Latitude, longitude and elevation, then the map and its helpers. The fields are the record; everything else writes into them. */
export function SiteLocationField({ value, onChange, errors = {}, disabled = false, map = true, online, className }: SiteLocationFieldProps) {
  const m = useMessages()
  const reachable = useOnline(online)
  const [failed, setFailed] = useState(false)
  const [attempt, setAttempt] = useState(0)
  const [shown, setShown] = useState(false)
  const available = reachable && !failed
  const set = (key: keyof SiteLocation) => (next: number | null) => onChange({ ...value, [key]: next })
  const place = (latitude: number, longitude: number) => onChange({ ...value, latitude, longitude })
  const location = useLocate((latitude, longitude, elevation) => onChange({ latitude, longitude, elevation: elevation ?? value.elevation }))
  const locating = location.state.status === "locating"
  const locateErrorId = useId()
  return (
    <div className={cn("grid gap-3", className)} data-site-location>
      <div className="grid grid-cols-3 gap-3">
        <NumberField label={m.site_latitude_field()} value={value.latitude} onChange={set("latitude")} min={-90} max={90} step={0.00001} field="latitudeDeg" error={errors.latitude} disabled={disabled} />
        <NumberField label={m.site_longitude_field()} value={value.longitude} onChange={set("longitude")} min={-180} max={180} step={0.00001} field="longitudeDeg" error={errors.longitude} disabled={disabled} />
        <NumberField label={m.site_elevation_field()} value={value.elevation} onChange={set("elevation")} step={1} field="elevationM" error={errors.elevation} disabled={disabled} />
      </div>
      {map ? (
        <div className="grid gap-2">
          <div className="flex items-end gap-2">
            {available ? <PlaceSearch disabled={disabled} onPlace={place} onUnavailable={() => setFailed(true)} /> : null}
            <Button variant="outline" disabled={disabled || locating} aria-busy={locating || undefined} aria-describedby={location.state.status === "error" ? locateErrorId : undefined} onClick={location.locate}>
              {locating ? <Spinner data-icon="inline-start" /> : <LocateFixed aria-hidden="true" data-icon="inline-start" />}
              {m.picker_locate()}
            </Button>
          </div>
          {location.state.status === "error" ? <ActionError id={locateErrorId} message={location.state.message} /> : null}
          {available && !shown ? (
            <Button variant="outline" className="self-start" disabled={disabled} onClick={() => setShown(true)}>
              {m.picker_map_show()}
            </Button>
          ) : available ? (
            <Suspense fallback={<MapLoading />}>
              <LazySiteMap key={attempt} latitude={value.latitude} longitude={value.longitude} onPick={place} onUnavailable={() => setFailed(true)} disabled={disabled} />
            </Suspense>
          ) : (
            <Notice
              tone="offline"
              title={m.picker_map_unavailable()}
              actions={
                <Button
                  variant="outline"
                  size="sm"
                  disabled={!reachable}
                  onClick={() => {
                    setFailed(false)
                    setAttempt((n) => n + 1)
                  }}
                >
                  {m.verb_retry()}
                </Button>
              }
            />
          )}
        </div>
      ) : null}
    </div>
  )
}

/** The map's Suspense fallback; `data-pending` marks it as a stand-in for what is still loading. */
function MapLoading() {
  return (
    <div data-pending className="flex h-56 w-full items-center justify-center rounded-md border border-border bg-muted">
      <Spinner />
    </div>
  )
}

interface Place {
  value: string
  label: string
  latitude: number
  longitude: number
}

type PlaceState = { status: "idle" } | { status: "searching" } | { status: "done"; places: Place[] }

/** Nominatim's search result, the fields this picker reads. */
interface NominatimPlace {
  place_id: number
  display_name: string
  lat: string
  lon: string
}

/** Typed input only: Base UI also writes the input when an item is chosen or the popup closes. */
const TYPED = new Set(["input-change", "input-clear", "input-paste"])

/**
 * Find a place by name. A request runs only on Search or Enter, never while
 * typing, and never closer than 1 s to the last; a newer query cancels the
 * one in flight. A failed request makes the map unavailable, so the host
 * stops offering it.
 */
function PlaceSearch({ disabled, onPlace, onUnavailable }: { disabled: boolean; onPlace: (latitude: number, longitude: number) => void; onUnavailable: () => void }) {
  const m = useMessages()
  const [query, setQuery] = useState("")
  const [submitted, setSubmitted] = useState("")
  const [state, setState] = useState<PlaceState>({ status: "idle" })
  const unavailable = useRef(onUnavailable)
  unavailable.current = onUnavailable
  const searchable = query.trim().length >= PLACE_MIN_QUERY
  const submit = () => {
    if (searchable) setSubmitted(query.trim())
  }

  useEffect(() => {
    const text = submitted
    if (text.length < PLACE_MIN_QUERY) {
      setState({ status: "idle" })
      return
    }
    setState({ status: "searching" })
    const controller = new AbortController()
    const wait = Math.max(0, lastPlaceSearchAt + PLACE_INTERVAL_MS - Date.now())
    const timer = window.setTimeout(() => {
      lastPlaceSearchAt = Date.now()
      const url = `${PLACE_SEARCH_URL}?${new URLSearchParams({ q: text, format: "jsonv2", limit: "6", "accept-language": getLocale() })}`
      fetch(url, { signal: controller.signal, headers: { Accept: "application/json" } })
        .then((response) => {
          if (!response.ok) throw new Error(String(response.status))
          return response.json() as Promise<NominatimPlace[]>
        })
        .then((results) => {
          const places = results.map((r) => ({ value: String(r.place_id), label: r.display_name, latitude: roundCoordinate(Number(r.lat)), longitude: roundCoordinate(Number(r.lon)) }))
          setState({ status: "done", places: places.filter((p) => validLatLon(p.latitude, p.longitude)) })
        })
        .catch(() => {
          if (!controller.signal.aborted) unavailable.current()
        })
    }, wait)
    return () => {
      window.clearTimeout(timer)
      controller.abort()
    }
  }, [submitted])

  const places = state.status === "done" && submitted === query.trim() ? state.places : []
  return (
    <div className="flex min-w-0 flex-1 items-end gap-2">
      <Field label={m.picker_place_search()} className="min-w-0 flex-1">
        {(control) => (
          <Combobox
            items={places}
            filter={null}
            value={null}
            inputValue={query}
            onInputValueChange={(next, details) => {
              if (TYPED.has(details.reason)) setQuery(next)
            }}
            onValueChange={(place: Place | null) => {
              if (!place) return
              onPlace(place.latitude, place.longitude)
              setQuery("")
              setSubmitted("")
            }}
            disabled={disabled}
          >
            <ComboboxInput
              {...control}
              placeholder={m.picker_place_placeholder()}
              disabled={disabled}
              showTrigger={false}
              className="w-full"
              aria-busy={state.status === "searching" || undefined}
              onKeyDown={(event) => {
                if (event.key === "Enter" && query.trim() !== submitted) {
                  event.preventDefault()
                  submit()
                }
              }}
            />
            <ComboboxContent>
              <ComboboxEmpty>{state.status === "searching" ? m.picker_place_searching() : places.length === 0 && state.status === "done" && submitted === query.trim() ? m.picker_place_none() : m.picker_place_hint()}</ComboboxEmpty>
              <ComboboxList>
                {(place: Place) => (
                  <ComboboxItem key={place.value} value={place}>
                    <span className="line-clamp-2">{place.label}</span>
                  </ComboboxItem>
                )}
              </ComboboxList>
            </ComboboxContent>
          </Combobox>
        )}
      </Field>
      <Button variant="outline" disabled={disabled || !searchable} onClick={submit}>
        {m.picker_place_submit()}
      </Button>
    </div>
  )
}

type LocateState = { status: "idle" } | { status: "locating" } | { status: "error"; message: string }

/** The browser's position, for "Use my location"; refused or unavailable becomes the message to show beside the button. */
function useLocate(onLocate: (latitude: number, longitude: number, elevation: number | null) => void) {
  const m = useMessages()
  const [state, setState] = useState<LocateState>({ status: "idle" })
  function locate() {
    if (!("geolocation" in navigator)) {
      setState({ status: "error", message: m.picker_locate_unavailable() })
      return
    }
    setState({ status: "locating" })
    navigator.geolocation.getCurrentPosition(
      (position) => {
        setState({ status: "idle" })
        const { latitude, longitude, altitude } = position.coords
        onLocate(roundCoordinate(latitude), roundCoordinate(longitude), altitude === null ? null : Math.round(altitude))
      },
      (error) => setState({ status: "error", message: error.code === error.PERMISSION_DENIED ? m.picker_locate_denied() : m.picker_locate_unavailable() }),
      { enableHighAccuracy: false, timeout: 10_000, maximumAge: 600_000 },
    )
  }
  return { state, locate }
}

// ---------------------------------------------------------------------------
// TargetPicker
// ---------------------------------------------------------------------------

/** Where a result came from; an online result names the provider that answered it. */
export type TargetSource = "mine" | "catalogue" | "simbad" | "sesame"

const SOURCE_ORDER: readonly TargetSource[] = ["mine", "catalogue", "sesame", "simbad"]

export interface TargetOption {
  id: string
  /** The designation: "NGC 7000". */
  name: string
  /** One line under the name: an alias, the type, the coordinates. */
  detail?: string
  /** Already chosen: shown as "Added" and not pickable. */
  added?: boolean
  /** The object class this result lists under ("Galaxies"); results of one source split into one labelled group per class, in order of first appearance. */
  group?: string
}

export interface TargetResultGroup {
  source: TargetSource
  items: readonly TargetOption[]
  /** A remote lookup's state: running, unreachable, turned off, or skipped for a reason the setting does not confirm. Shown under the field, so it reads without opening the list. */
  status?: "loading" | "error" | "off" | "unavailable"
}

export interface TargetPickerProps extends Pick<FieldProps, "label" | "description" | "error" | "required" | "id" | "className"> {
  query: string
  onQueryChange: (query: string) => void
  /** The host's results for `query`, by source. */
  groups: readonly TargetResultGroup[]
  /** The result's primary action: open it, add it, choose it. The input clears afterwards. */
  onPick: (option: TargetOption, source: TargetSource) => void
  /** The current search failed: the list says so, with Retry, and shows no matches: the list says so. Loading wins while a retry runs. */
  searchFailed?: boolean
  onRetry?: () => void
  placeholder?: string
  disabled?: boolean
}

interface PickerItem extends TargetOption {
  source: TargetSource
}

function sourceLabel(m: ReturnType<typeof useMessages>, source: TargetSource): string {
  return source === "mine" ? m.project_search_my_targets() : source === "catalogue" ? m.project_search_catalogues() : source === "sesame" ? m.targets_source_sesame() : m.targets_source_simbad()
}

function lookupLine(m: ReturnType<typeof useMessages>, status: NonNullable<TargetResultGroup["status"]>): string {
  return status === "loading" ? m.targets_lookup_searching() : status === "error" ? m.targets_lookup_unreachable() : status === "unavailable" ? m.targets_lookup_no_results() : m.settings_lookup_off_title()
}

/** Search across My targets, the catalogues and the online lookup; a result acts when chosen (click or Enter). */
export function TargetPicker({ query, onQueryChange, groups, onPick, searchFailed = false, onRetry, placeholder, disabled = false, label, description, ...chrome }: TargetPickerProps) {
  const m = useMessages()
  const ordered = SOURCE_ORDER.flatMap((source) => groups.filter((g) => g.source === source))
  const items = ordered
    .filter((g) => g.items.length > 0)
    .flatMap((g) => {
      const classes = [...new Set(g.items.map((item) => item.group))]
      return classes.map((group) => ({
        value: group === undefined ? g.source : `${g.source}:${group}`,
        label: group === undefined ? sourceLabel(m, g.source) : `${sourceLabel(m, g.source)} · ${group}`,
        items: g.items.filter((item) => item.group === group).map((item): PickerItem => ({ ...item, source: g.source })),
      }))
    })
  const lookups = ordered.filter((g): g is TargetResultGroup & { status: NonNullable<TargetResultGroup["status"]> } => g.status !== undefined)
  const searching = lookups.some((g) => g.status === "loading")
  // A pending retry shows loading, not the previous failure.
  const failed = searchFailed && !searching
  const noMatch = query.trim() !== "" && items.length === 0 && !searching && !searchFailed
  const status = [...lookups.map((g) => lookupLine(m, g.status)), ...(noMatch ? [m.targets_no_match({ query: query.trim() })] : [])]
  return (
    <Field
      {...chrome}
      label={label}
      description={
        status.length > 0 || description ? (
          <span role="status" className="inline-flex flex-wrap items-center gap-x-2" data-target-picker-status>
            {searching ? <Spinner className="size-3" /> : null}
            {[...status, ...(description ? [description] : [])].map((line, index) => (
              <span key={index}>{line}</span>
            ))}
          </span>
        ) : undefined
      }
    >
      {(control) => (
        <Combobox
          items={items}
          filter={null}
          value={null}
          inputValue={query}
          onInputValueChange={(next, details) => {
            if (TYPED.has(details.reason)) onQueryChange(next)
          }}
          onValueChange={(item: PickerItem | null) => {
            if (!item || item.added) return
            const { source, ...option } = item
            onPick(option, source)
            onQueryChange("")
          }}
          itemToStringLabel={(item: PickerItem) => item.name}
          disabled={disabled}
        >
          <ComboboxInput {...control} placeholder={placeholder ?? m.project_search_placeholder()} disabled={disabled} showTrigger={false} className="w-full" />
          <ComboboxContent>
            {failed ? (
              <div role="alert" className="flex items-center gap-2 px-2 py-1.5 text-sm text-muted-foreground">
                <span>{m.picker_search_failed()}</span>
                {onRetry ? (
                  <Button variant="outline" size="sm" onClick={onRetry}>
                    {m.verb_retry()}
                  </Button>
                ) : null}
              </div>
            ) : (
              <ComboboxEmpty>{searching ? lookupLine(m, "loading") : m.fields_no_match()}</ComboboxEmpty>
            )}
            <ComboboxList>
              {(group: (typeof items)[number]) => (
                <ComboboxGroup key={group.value} items={group.items}>
                  <ComboboxLabel>{group.label}</ComboboxLabel>
                  <ComboboxCollection>
                    {(item: PickerItem) => (
                      <ComboboxItem key={`${item.source}:${item.id}`} value={item} disabled={item.added}>
                        <span className="flex min-w-0 flex-1 flex-col">
                          <span className="truncate font-medium">{item.name}</span>
                          {item.detail ? <span className="truncate text-xs text-muted-foreground">{item.detail}</span> : null}
                        </span>
                        {item.added ? <span className="shrink-0 text-xs text-muted-foreground">{m.project_search_added()}</span> : null}
                      </ComboboxItem>
                    )}
                  </ComboboxCollection>
                </ComboboxGroup>
              )}
            </ComboboxList>
          </ComboboxContent>
        </Combobox>
      )}
    </Field>
  )
}
