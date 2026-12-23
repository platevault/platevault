/**
 * The route contract (spec 020 FR-005, FR-009): the search keys each route
 * accepts and their types, in one place. Each route's `validateSearch` is
 * built here (`searchValidator`); it keeps only the keys its route declares
 * and drops a value that does not parse, so an unknown key or a bad value
 * never reaches a page. The app router runs in TanStack's strict search
 * mode (routes.tsx), so the dropped keys also leave the URL.
 *
 * The Import sheet opens over every page (features/library/import-sheet.tsx),
 * so its keys (`OVERLAY_SEARCH`) sit on the root route and every route keeps
 * them. The router parses `?q=42` as a number and `?flag=true` as a
 * boolean; a text key takes those back as the string the page reads.
 *
 * `routeLink` builds a link whose search keys are checked against the
 * destination route at compile time.
 */
import type { BuiltinPreset } from "@/api/ipc"
import { defaultStringifySearch } from "@tanstack/react-router"
import { ISSUE_SEVERITIES } from "@/components/app/issue-copy"
import { BANDS, CATALOGUES, parseSort } from "@/features/targets/targets-model"

/** Reads one search value: the typed value, or undefined to drop it. */
type Parser<T> = (value: unknown) => T | undefined

/** Any non-empty text; a number or boolean the router parsed reads as its text. */
const text: Parser<string> = (value) => {
  if (typeof value === "string") return value === "" ? undefined : value
  if (typeof value === "number" || typeof value === "boolean") return String(value)
  return undefined
}

/** One of `values`; anything else is dropped. */
function oneOf<const T extends string>(values: readonly T[]): Parser<T> {
  return (value) => {
    const read = text(value)
    return values.find((v) => v === read)
  }
}

/** A comma-separated list of `values`: keeps the known entries, drops the key when none is known. */
function listOf(values: readonly string[]): Parser<string> {
  return (value) => {
    const picked = new Set((text(value) ?? "").split(","))
    const kept = values.filter((v) => picked.has(v))
    return kept.length ? kept.join(",") : undefined
  }
}

/** A calendar date `YYYY-MM-DD` that exists (2028-02-29 does, 2027-02-29 does not). */
const date: Parser<string> = (value) => {
  const read = text(value)
  if (!read || !/^\d{4}-\d{2}-\d{2}$/.test(read)) return undefined
  const parsed = Date.parse(`${read}T00:00:00Z`)
  return !Number.isNaN(parsed) && new Date(parsed).toISOString().slice(0, 10) === read ? read : undefined
}

/** A Targets sort (features/targets/targets-model.ts `parseSort`): a known column, `-` for descending. */
const sort: Parser<string> = (value) => {
  const read = text(value)
  return parseSort(read) ? read : undefined
}

type Schema = Record<string, Parser<string | string[]>>
type SearchOf<S extends Schema> = { -readonly [K in keyof S]?: S[K] extends Parser<infer T> ? T : never }

/** A key repeated once per value (`?rig=a&rig=b`): the non-empty values, each once; a single value reads as a list of one. */
const repeated: Parser<string[]> = (value) => {
  const read = (Array.isArray(value) ? value : [value]).flatMap((v) => text(v) ?? [])
  return read.length > 0 ? [...new Set(read)] : undefined
}

/**
 * The router's `stringifySearch`: its default, with a list of text values written as the key repeated
 * once per value (`rig=a&rig=b`), which `parseSearch` already reads back as a list. The default writes
 * a list as one JSON value.
 */
export function stringifySearch(search: Record<string, unknown>): string {
  const lists = Object.entries(search).filter((entry): entry is [string, string[]] => Array.isArray(entry[1]) && entry[1].every((v) => typeof v === "string"))
  const listKeys = new Set(lists.map(([key]) => key))
  const rest = defaultStringifySearch(Object.fromEntries(Object.entries(search).filter(([key]) => !listKeys.has(key))))
  const params = new URLSearchParams(rest)
  for (const [key, values] of lists) for (const value of values) params.append(key, value)
  const query = params.toString()
  return query ? `?${query}` : ""
}

/** A route's `validateSearch`: only the keys `schema` names, each only when it parses. */
export function searchValidator<S extends Schema>(schema: S): (search: Record<string, unknown>) => SearchOf<S> {
  return (search) => {
    const out: Record<string, string | string[]> = {}
    for (const [key, parse] of Object.entries(schema)) {
      const value = parse(search[key])
      if (value !== undefined) out[key] = value
    }
    return out as SearchOf<S>
  }
}

/** The Issues filter the status-bar counters link with (components/app/issue-actions.ts). */
const issues = oneOf(["with-issues", "dismissed"])
/** A dialog or sheet a link opens once (`?new=open`, `?duplicate=open`, `?apply=open`). */
const opened = oneOf(["open"])

const BUILTIN_PRESETS = [
  "best_tonight_broadband",
  "narrowband_moon_up",
  "emission_nebulae_ha",
  "galaxies_dark_sky",
  "planetary_nebulae_oiii",
  "mosaic_candidates",
  "fits_nicely",
] as const satisfies readonly BuiltinPreset[]
// A preset the bindings add and this list misses fails to compile here.
const PRESETS_COMPLETE: [Exclude<BuiltinPreset, (typeof BUILTIN_PRESETS)[number]>] extends [never] ? true : never = true
void PRESETS_COMPLETE

/** Session intake's steps (features/library/session-intake.tsx `INTAKE_STEPS`). */
export const INTAKE_STEP_VALUES = ["target", "rig", "review"] as const
/** A Project's tabs (features/projects/project-page.tsx `PROJECT_TABS`), and the old `wrap-up` link it redirects. */
export const PROJECT_STAGE_VALUES = ["sessions", "calibrate", "view", "output", "wrap-up"] as const
/** The Sessions filters (features/library/sessions-page.tsx `FILTERS`), Needs review and All. */
export const SESSION_FILTER_VALUES = ["all", "needs-review", "needs-target", "not-in-project", "needs-calibration", "duplicates", "trashed"] as const
/** The Import sheet's steps (features/library/import-dialog.tsx `STEPS`). */
export const IMPORT_STEP_VALUES = ["source", "review", "run"] as const

/** The Import sheet's keys, on every route (the root's search). */
export const OVERLAY_SEARCH = {
  sheet: oneOf(["import"]),
  importId: text,
  importStep: oneOf(IMPORT_STEP_VALUES),
  importLocation: text,
} satisfies Schema

/** The Targets list's state; a Target page keeps it so its breadcrumb returns to the same list. */
const TARGETS_SEARCH = {
  q: text,
  lookup: oneOf(["1"]),
  view: oneOf(["planned"]),
  mode: oneOf(["browse"]),
  cat: listOf(CATALOGUES),
  good: listOf(BANDS),
  fav: oneOf(["yes", "no"]),
  preset: oneOf(BUILTIN_PRESETS),
  sort,
  saved: text,
  night: date,
  site: text,
  project: text,
  rig: text,
} satisfies Schema

/** Every registered route pattern and the search keys it accepts (besides `OVERLAY_SEARCH`). */
export const ROUTE_SEARCH = {
  "/": {},
  "/design-system": { review: text, reviewStep: text },
  "/sessions": { filter: oneOf(SESSION_FILTER_VALUES), issues, severity: oneOf(ISSUE_SEVERITIES), library: oneOf(["1"]), q: text, group: oneOf(["night", "rig"]), rig: repeated, pending: oneOf(["1"]), open: text },
  "/sessions/$sessionId": { step: oneOf(INTAKE_STEP_VALUES) },
  "/sessions/$sessionId/duplicates": {},
  "/import": { import: text, step: oneOf(IMPORT_STEP_VALUES), location: text },
  "/projects": { issues, new: opened, target: text, targetName: text, rig: text },
  "/projects/$projectId": { stage: oneOf(PROJECT_STAGE_VALUES), duplicate: opened, apply: opened, issues, site: text },
  "/targets": TARGETS_SEARCH,
  "/targets/$targetId": TARGETS_SEARCH,
  "/calibration": { master: text, view: oneOf(["raws"]), filter: oneOf(["to-stack"]) },
  "/activity": { issues, project: text },
  "/settings": {},
  "/settings/appearance": {},
  "/settings/help": {},
  "/settings/locations": { locationId: text, issues, add: oneOf(["captures"]) },
  "/settings/equipment": { rigId: text },
  "/settings/matching": {},
  "/settings/naming": {},
  "/settings/sites": {},
  "/settings/targets": {},
  "/settings/goal-templates": {},
  "/settings/applications": {},
  "/settings/updates": {},
  "/settings/about": {},
  "/setup": {},
} as const satisfies Record<string, Schema>

export type RoutePath = keyof typeof ROUTE_SEARCH
/** The search a route accepts, typed. */
export type RouteSearch<P extends RoutePath> = SearchOf<(typeof ROUTE_SEARCH)[P]>

/** The root's `validateSearch`: the Import sheet's keys. */
export const overlaySearch = searchValidator(OVERLAY_SEARCH)

/** `path`'s `validateSearch`. */
export function routeSearch<P extends RoutePath>(path: P): (search: Record<string, unknown>) => RouteSearch<P> {
  return searchValidator(ROUTE_SEARCH[path] as Schema) as (search: Record<string, unknown>) => RouteSearch<P>
}

/** A router search as plain strings, for code that carries it on unchanged (the Import sheet's page behind). */
export function stringSearch(search: Record<string, unknown>): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [key, value] of Object.entries(search)) {
    const read = text(value)
    if (read !== undefined) out[key] = read
  }
  return out
}

type ParamsOf<P extends string> = P extends `${string}$${infer Name}/${infer Rest}` ? Name | ParamsOf<Rest> : P extends `${string}$${infer Name}` ? Name : never

/** A link to `to` whose search keys and values are checked against that route; `params` when its path has any. */
export function routeLink<P extends RoutePath>(
  to: P,
  ...[options]: ParamsOf<P> extends never ? [options?: { search?: RouteSearch<P> }] : [options: { params: Record<ParamsOf<P>, string>; search?: RouteSearch<P> }]
): { to: P; params?: Record<string, string>; search?: Record<string, string> } {
  const link: { to: P; params?: Record<string, string>; search?: Record<string, string> } = { to }
  if (options && "params" in options) link.params = options.params
  if (options?.search) link.search = stringSearch(options.search)
  return link
}
