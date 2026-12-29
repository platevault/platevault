/**
 * Targets (`/targets`, PLAN-TGT-FR-01..18): the planning list on a
 * ListPage, every planning value as the library computed it
 * (`planning_target_rows`) for the page's night at its planning site under
 * Home's stored criteria.
 *
 * - Header: the night (NightPicker, `?night=`, tonight by default) and the
 *   planning site (SitePicker, `?site=`, the default site by default) with
 *   the night's darkness window and Moon, once (PLAN-TGT-FR-07). Actions:
 *   Moon limits….
 * - Views: My targets (the default), Browse catalogues (`?mode=browse`) and
 *   Planned (`?view=planned`): every window of every Planned Target over
 *   the page's night and the six after it, grouped by night
 *   (`planning_review_plan_calendar_export`). Its header adds Export
 *   calendar… (one `.ics` of all of them) and Enable notifications… (every
 *   Planned Target's reminders at one lead time). It has no Favourite
 *   filter; with `?project=` it lists only that Project's subjects, each
 *   with its unmet goals (PLAN-TGT-FR-18, J29 S12).
 * - Filter bar (targets-filter-bar.tsx), above every view's list, the same
 *   controls once in each view: the search narrows the rows by name and
 *   catalogue ID (`?q=`; "Search online", `?lookup=1`, asks the library, the
 *   bundled catalogues and the online lookup instead); the facets
 *   Catalogues, Suitable filters and Favourite; Presets ▾; the planning
 *   criteria, which only filter; Clear Project (with a Project context); the
 *   match count; Clear filters while a filter is active.
 * - Toolbar: the rig selector (no rig, each saved rig from
 *   `library_list_equipment`, or this Project's rigs) picks the rigs Fit,
 *   the Filters strip and the presets plan for (PLAN-TGT-FR-11).
 * - Rows: the library sorts (unknown values last, catalogue order); a header
 *   click asks it for that sort. With Suitable filters and no header sort,
 *   the rows order by the longest clear time among the chosen bands
 *   (PLAN-TGT-FR-15). Altitude plots the library's samples across the night
 *   with its darkness shaded (PLAN-TGT-FR-04); Filters is the graded band
 *   strip (PLAN-TGT-FR-06). A row in My targets opens its Target page; any
 *   other row, like a search result, is added to My targets as a favourite
 *   and the list stays as it is (search.ts).
 *
 * Without Home's criteria the rows still list: the planning values read
 * unknown with that reason, and the page's notice sends the user to Home.
 */
import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate, useSearch } from "@tanstack/react-router"
import { BellRing, CalendarArrowDown, CalendarClock, Check, Crosshair, MoonStar, Search, Star, Telescope } from "lucide-react"
import { type ReactNode, useEffect, useRef, useState } from "react"
import { type ActionResult, library, PLANNER_CATALOGUES, type ObservingWindow_Serialize, type PlanCalendarQuery_Deserialize, type PlanCalendarReview_Serialize, type PlanCriteriaValues, type PlanMoonAvoidance, type ProjectPlanning_Serialize, type Recommendation, type TargetsQuery_Deserialize, type TargetRow_Serialize, type TargetsBasis_Serialize, type TargetsPage_Serialize, type TargetsSearchResult, type TargetsSearchSource } from "@/api/ipc"
import { useAddPrerequisite } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { ListOperationRow, ListPopover, ListRows } from "@/components/app/status-bar"
import type { Action, Column, Facet, MenuItem } from "@/components/app/contracts"
import { ActionError, EmptyState, type PageNotice, TableSkeleton, UnknownValue } from "@/components/app/feedback"
import type { FacetPatch } from "@/components/app/filter-bar"
import { NightPicker, SitePicker } from "@/components/app/pickers"
import { failureMessage, readFailureText } from "@/components/app/run-result"
import { GradeBadges } from "@/components/domain/grade-badges"
import { MoonLimitsDialog } from "@/components/domain/moon-limits"
import { pickPlanningSite, usePlanningSite } from "@/components/domain/planning-site"
import { formatMultiplier, MOON_LIMITS } from "@/components/domain/moon-penalty"
import { AltitudeSpark, DarkLine, MoonLine, MoonPenaltyLegend, MoonPenaltyNight, type Darkness } from "@/components/domain/sky-lines"
import { ListPage } from "@/components/templates/list-page"
import { DetailPage } from "@/components/templates/detail-page"
import { formatCount, formatDecimal, formatDegrees, formatList } from "@/lib/format"
import { WhyGuidance } from "@/components/domain/why-guidance"
import type { Messages } from "@/lib/i18n"
import { suitableFacet } from "./good-tonight"
import { favouriteAction, planAction, RecommendationBadge, Unknown } from "./parts"
import { PlannedCalendar, plannedNights } from "./planned-calendar"
import { ExportPlanCalendarDialog, PlanRemindersDialog, usePlanNotificationsNotice } from "./planned-tools"
import { equipmentQuery, libraryQueryWhen, PLAN_NIGHTS, presetsQuery, sitesQuery, targetsWrite, useEffectiveCriteria } from "./queries"
import { type Cone, CONE_LIMIT, CoordinateSearchBar, coordinateColumns, hitResult } from "./coordinate-search"
import { useResultAction } from "./search"
import { darknessTonight, moonTonight, sparkNight, sparkOf } from "./sky-tonight"
import {
  bandGrades,
  capturedText,
  catalogueName,
  fitText,
  imgTimeText,
  oppositionText,
  facetSearch,
  presetDefinition,
  presetFilters,
  presetSearch,
  recommendationText,
  readState,
  type SearchParams,
  sortColumn,
  sortParam,
  type TargetsState,
  type TargetsView,
  targetsQuery,
  viewSearch,
} from "./targets-model"
import { initialCriteria, sameCriteria } from "./targets-filter"
import { TargetsFilterBar, useCriteriaFilter } from "./targets-filter-bar"
import { activePreset, parsePresetId, presetItems, RenamePresetDialog, usePresetWrites } from "./targets-presets"

/** Searches start at two characters, as the library's search does. */
const MIN_QUERY = 2
/** The pause after typing before the search runs (each search may ask the online lookup). */
const SEARCH_DELAY_MS = 300

/** A row with its place in the library's order, so the table keeps that order. */
interface RowView {
  row: TargetRow_Serialize
  position: number
}

/** Drop the keys a patch clears, so the URL holds only what is set. */
function cleaned(search: SearchParams): SearchParams {
  return Object.fromEntries(Object.entries(search).filter(([, value]) => value !== undefined && value !== "")) as SearchParams
}

export function TargetsPage() {
  const m = useMessages()
  const navigate = useNavigate()
  const AddSite = useAddPrerequisite("site")
  const client = useQueryClient()
  const search = useSearch({ strict: false }) as SearchParams
  const shared = usePlanningSite()
  // The URL's site wins; without one the shared planning site applies (J20 S7).
  const state = { ...readState(search), siteId: search.site ?? shared }
  const query = (search.q ?? "").trim()
  // The bar's search narrows the list; "Search catalogues and online" (`?lookup=1`) asks the library instead.
  const asked = query.length >= MIN_QUERY && String(search.lookup ?? "") === "1"

  const sites = useQuery(sitesQuery())
  const planned = state.view === "planned"
  // The Planned view reads the page too, for its site, night and criteria.
  // The bar's search, Catalogues and edited criteria filter in the library, before it pages (PLAN-TGT-FR-15).
  // The criteria the bar started from, from the last unedited response: edits equal to them filter nothing.
  const [startedFrom, setStartedFrom] = useState<PlanCriteriaValues | null>(null)
  // Until a response names them (an online lookup reads no rows), the bar starts from the criteria the scope plans under.
  const effective = useEffectiveCriteria(state.projectId)
  const start = startedFrom ?? effective
  const criteria = useCriteriaFilter(start)
  const edited = criteria.whole && !sameCriteria(criteria.whole, start) ? criteria.whole : null
  // Another Project's list starts from its own criteria: edits made over the last one go, and the start is read again.
  const [seenProject, setSeenProject] = useState(state.projectId)
  if (seenProject !== state.projectId) {
    setSeenProject(state.projectId)
    setStartedFrom(null)
    criteria.reset()
  }
  // The Planned view reads every match: its windows are intersected with these rows, so a paged list would drop matches past the cap. Only the library table is paged.
  const listQuery: TargetsQuery_Deserialize = { ...targetsQuery(state), catalogues: state.catalogues, text: query || null, criteria: edited, ...(planned ? { limit: null, favourite: null } : {}) }
  // The previous page stays while a filter change reads the next one.
  const page = useQuery({ ...libraryQueryWhen("planningTargetRows", asked ? null : [listQuery]), placeholderData: keepPreviousData })
  // From two characters the bundled catalogues are searched beside My targets, without waiting for "Search online" (PLAN-TGT-AC-03, FR-03).
  // Not tied to the saved page: an add refreshes it, and the search must stay open (J35 S5).
  const searching = asked || (query.length >= MIN_QUERY && !planned)
  const pageBasis = page.data?.basis ?? null
  const planQuery: PlanCalendarQuery_Deserialize | null =
    planned && pageBasis && page.data ? { siteId: pageBasis.site.id, firstNight: pageBasis.night, nights: PLAN_NIGHTS, criteria: page.data.criteria.values, moonCurves: state.rigs } : null
  const plan = useQuery(libraryQueryWhen("planningReviewPlanCalendarExport", planQuery ? [planQuery] : null))
  // With a Project, the Planned view reads its name and each subject's goal gaps (J29 S12).
  const projectPlan = useQuery(
    libraryQueryWhen(
      "planningProjectWindows",
      planned && state.projectId && pageBasis && page.data ? [{ projectId: state.projectId, siteId: pageBasis.site.id, firstNight: pageBasis.night, nights: 1, criteria: page.data.criteria.values }] : null,
    ),
  )
  const presets = useQuery(presetsQuery(state.rigs))
  const equipment = useQuery(equipmentQuery())
  const results = useQuery(libraryQueryWhen("targetsSearch", searching ? [query] : null))
  // Coordinate search: the local cone read, never the online lookup (LIB-FR-13).
  const [coordinates, setCoordinates] = useState<{ cone: Cone | null } | null>(null)
  const cone = useQuery(libraryQueryWhen("librarySearchTargets", coordinates?.cone ? [null, coordinates.cone, CONE_LIMIT] : null))
  // Tonight's date at the default site, for Today, only while another night is chosen.
  const tonight = useQuery(libraryQueryWhen("planningTonight", state.night ? [{ night: null }] : null))
  const [dialog, setDialog] = useState<"moon" | "rename" | "plan-export" | "plan-reminders" | null>(null)
  // The Targets Enable notifications… covers: every Planned Target, or only the blocked ones a legacy Retry reviews.
  const [reminderScope, setReminderScope] = useState<string[] | null>(null)
  const libraryCriteria = useQuery(libraryQueryWhen("planningLibraryCriteria", []))
  // Guidance explains the curves the shown rows were graded under: the page's own criteria, edits included.

  const setParams = (patch: SearchParams) => void navigate({ to: "/targets", search: cleaned({ ...search, ...patch }), replace: true })
  const openTarget = (targetId: string) => void navigate({ to: "/targets/$targetId", params: { targetId }, search: cleaned(search) })
  const result = useResultAction(openTarget, query)
  const savedPresets = presets.data?.saved ?? []
  const activeSaved = savedPresets.find((p) => p.id === search.saved) ?? null
  const writes = usePresetWrites(
    presetFilters(state),
    (preset) => setParams({ saved: preset.id }),
    (preset) => (search.saved === preset.id ? setParams({ saved: undefined }) : undefined),
  )

  const data: TargetsPage_Serialize | undefined = page.data
  const planRecord = useQuery(libraryQueryWhen("planningPlan", []))
  const rows = data?.rows ?? []
  const initial = initialCriteria({ page: data ?? null })
  // Only an unedited, current response names the starting criteria: a filtered one echoes the edits and would pass them off as the baseline.
  if (initial && listQuery.criteria === null && !page.isPlaceholderData && !sameCriteria(initial, startedFrom)) setStartedFrom(initial)
  const searchBox = useSearchBox(search.q ?? "", (q) => setParams({ q: q || undefined }))
  const shown: RowView[] = rows.map((row, position) => ({ row, position }))
  const projectId = state.projectId
  const projectName = projectId ? (rows.flatMap((r) => r.projects).find((p) => p.projectId === projectId)?.name ?? null) : null

  /** Open a row in My targets; add any other row to My targets as a favourite. */
  const activate = (row: TargetRow_Serialize) => (row.inMyTargets ? openTarget(row.target.id) : void result.act(asResult(row)))

  const darkness = darknessTonight(data?.darkness ?? null)
  const columns = targetColumns(m, state, data, darkness, result.pending, data?.criteria.values.moon ?? null)
  const rowActions = (v: RowView): MenuItem[] => {
    const row = v.row
    const open: MenuItem[] = row.inMyTargets ? [{ id: "open", label: m.verb_open(), run: () => openTarget(row.target.id) }, { separator: true }] : []
    const fav: Action = row.saved ? favouriteAction(m, client, row.target.id, row.favourite, row.target.designation) : { id: "favourite-add", label: m.targets_favourite_add(), icon: Star, run: () => result.act(asResult(row)) }
    const saveFirst = row.saved
      ? undefined
      : async (): Promise<ActionResult<string>> => {
          // A plain save never sets Favourite, so a refused plan leaves no star to clear.
          const saved = await library.librarySaveTarget({ source: "seed", id: row.target.id }, null)
          if (!saved.ok) return saved
          const id = saved.data.candidate.id
          return { ok: true, data: id }
        }
    const plan = planAction(m, client, row.target.id, planRecord, saveFirst)
    return [...open, fav, plan]
  }

  const facets: Facet[] = []
  facets.push({ id: "cat", label: m.targets_catalogues(), kind: "multi", value: state.catalogues, options: PLANNER_CATALOGUES.map((c) => ({ value: c, label: catalogueName(c) })) })
  // Suitable filters stays in the bar without graded bands; it then has nothing to pick.
  facets.push(suitableFacet(m, data?.bands ?? [], state.suitableBands))
  // The Planned view has no Favourite filter (PLAN-TGT-FR-18).
  if (!planned)
    facets.push({
      id: "fav",
      label: m.targets_favourite(),
      kind: "single",
      value: state.favourite,
      options: [
        { value: "yes", label: m.targets_favourite_yes() },
        { value: "no", label: m.targets_favourite_no() },
      ],
    })
  // Clear empties every facet in one patch, so the URL changes once with all of them.
  const onFacets = (patch: FacetPatch) => setParams(facetSearch(patch))

  const filterActive =
    state.catalogues.length > 0 || state.suitableBands.length > 0 || (!planned && state.favourite !== "") || state.preset !== null || activeSaved !== null || searchBox.value !== "" || criteria.changed
  const clearFilters = () => {
    criteria.reset()
    searchBox.onChange("")
    setParams({ q: undefined, lookup: undefined, cat: undefined, good: undefined, fav: undefined, preset: undefined, saved: undefined })
  }

  const barActions: Action[] = [{ id: "coordinate-search", label: m.targets_coordinates_search_by(), icon: Crosshair, run: () => setCoordinates({ cone: null }) }]
  // Clear Project leaves a single chosen rig; only "this Project's rigs" goes with the Project.
  if (projectId) barActions.push({ id: "clear-project", label: m.targets_clear_project(), run: () => setParams({ project: undefined, rig: state.rigs.kind === "project" ? undefined : search.rig }) })

  const views = {
    label: m.targets_view(),
    items: [
      { id: "my", label: m.project_search_my_targets() },
      { id: "browse", label: m.targets_browse_catalogues() },
      { id: "planned", label: m.targets_view_planned() },
    ],
    value: state.view,
    onChange: (id: string) => setParams({ ...viewSearch(id as TargetsView), cat: id === "browse" ? search.cat : undefined, saved: undefined }),
  }

  const basis = data?.basis ?? null
  const today = state.night ? (tonight.data?.night ?? null) : (basis?.night ?? null)
  const moon = data?.moon ? moonTonight(data.moon) : null
  const context = (
    <>
      {today ? <NightPicker value={state.night ?? today} today={today} weekJumps onChange={(night) => setParams({ night: night === today ? undefined : night })} /> : null}
      {sites.data ? (
        <SitePicker
          value={basis?.site.id ?? state.siteId ?? sites.data.defaultSiteId}
          sites={sites.data.sites}
          defaultSiteId={sites.data.defaultSiteId}
          onChange={(site) => {
            // The pick is the shared planning site too, so a Project's Planning box follows it (J20 S7); never the default.
            const picked = site === sites.data.defaultSiteId ? null : site
            pickPlanningSite(picked)
            setParams({ site: picked ?? undefined })
          }}
          onManage={() => void navigate({ to: "/settings/sites" })}
          addSite={AddSite ? <AddSite /> : undefined}
        />
      ) : null}
      {basis ? <DarkLine darkness={darkness} timeZone={basis.timeZone} /> : null}
      {moon && basis ? <MoonLine moon={moon} timeZone={basis.timeZone} /> : null}
      {basis ? <MoonPenaltyLegend limits={MOON_LIMITS} /> : null}
    </>
  )

  const planNotice = usePlanNotificationsNotice(plan.data?.planned.map((t) => t.targetId) ?? [], planned, (blocked) => {
    setReminderScope(blocked)
    setDialog("plan-reminders")
  })
  const notice = pageNotice(m, {
    result,
    presetFailure: writes.failure,
    dismissPreset: writes.dismiss,
    page: data,
    simbadSkipped: searching && (results.data?.simbad.state === "not_searched" || results.data?.simbad.state === "off"),
    onAddSite: () => void navigate({ to: "/settings/sites" }),
    addSite: AddSite ? <AddSite /> : undefined,
  }) ?? planNotice

  const actions: Action[] = [{ id: "moon-limits", label: m.tonight_moon_limits(), icon: MoonStar, opensDialog: true, run: () => setDialog("moon") }]
  if (activeSaved) actions.push({ id: "rename-preset", label: m.targets_rename_preset(), opensDialog: true, run: () => setDialog("rename") })
  // The Planned view keeps the windows of the Targets the bar's filters and the Project keep.
  const kept = filterActive || projectId ? new Set(rows.map((row) => row.target.id)) : null
  const planRows = planWindows(plan.data).filter((r) => !kept || kept.has(r.targetId))
  if (planned) {
    const why = (action: string, reason: string): Action["unavailable"] => ({ action: m.actions_blocked({ action }), reason, blockers: [] })
    const waiting = plan.error ? readFailureText(m, plan.error) : page.error ? readFailureText(m, page.error) : m.common_loading()
    const exportLabel = m.plan_export_calendar()
    const notifyLabel = m.targets_enable_notifications()
    actions.push(
      {
        id: "plan-export",
        label: exportLabel,
        icon: CalendarArrowDown,
        opensDialog: true,
        run: () => setDialog("plan-export"),
        unavailable: !plan.data ? why(exportLabel, waiting) : planRows.length === 0 ? why(exportLabel, plan.data.planned.length === 0 ? m.targets_planned_empty() : m.plan_nothing_upcoming()) : undefined,
      },
      {
        id: "plan-reminders",
        label: notifyLabel,
        icon: BellRing,
        opensDialog: true,
        run: () => {
          setReminderScope(null)
          setDialog("plan-reminders")
        },
        unavailable: !plan.data ? why(notifyLabel, waiting) : plan.data.planned.length === 0 ? why(notifyLabel, m.targets_planned_empty()) : undefined,
      },
    )
  }
  const presetMenu = presets.data
    ? {
        items: presetItems(m, presets.data),
        active: activePreset(state.preset, activeSaved?.id ?? null),
        apply: (id: string) => {
          const picked = parsePresetId(id)
          if (picked?.kind === "builtin") setParams({ preset: picked.preset, saved: undefined, ...(state.view === "planned" ? viewSearch("my") : {}) })
          const saved = picked?.kind === "saved" ? savedPresets.find((p) => p.id === picked.id) : undefined
          if (saved) setParams(presetSearch(saved.filters, saved.id))
        },
        save: writes.save,
        remove: (id: string) => {
          const picked = parsePresetId(id)
          const saved = picked?.kind === "saved" ? savedPresets.find((p) => p.id === picked.id) : undefined
          if (saved) writes.remove(saved)
        },
      }
    : undefined

  const filterBar = (
    <TargetsFilterBar
      search={searchBox}
      facets={facets}
      onFacets={onFacets}
      presets={presetMenu}
      criteria={criteria}
      actions={barActions}
      active={filterActive}
      matchCount={searching ? (results.data?.results.length ?? 0) : planned ? planRows.length : (data?.total ?? 0)}
      onClear={clearFilters}
    />
  )
  const header = { title: m.nav_targets(), context, actions, views: { ...views, lead: filterBar }, notice }
  const moonCriteria = libraryCriteria.data
  const dialogs = (
    <>
      {moonCriteria ? (
        <MoonLimitsDialog
          record={moonCriteria}
          open={dialog === "moon"}
          onOpenChange={(open) => setDialog(open ? "moon" : null)}
          save={(moon) => targetsWrite(client, () => library.planningSaveLibraryCriteria({ ...moonCriteria.criteria, moon }, moonCriteria.revision))}
        />
      ) : null}
      {activeSaved ? <RenamePresetDialog preset={activeSaved} open={dialog === "rename"} onOpenChange={(open) => setDialog(open ? "rename" : null)} /> : null}
      {planQuery ? <ExportPlanCalendarDialog query={planQuery} open={dialog === "plan-export"} onOpenChange={(open) => setDialog(open ? "plan-export" : null)} /> : null}
      {planQuery && plan.data && page.data ? (
        <PlanRemindersDialog
          targets={reminderScope ? plan.data.planned.filter((t) => reminderScope.includes(t.targetId)) : plan.data.planned}
          criteria={page.data.criteria.values}
          open={dialog === "plan-reminders"}
          onOpenChange={(open) => setDialog(open ? "plan-reminders" : null)}
          onManageSites={() => void navigate({ to: "/settings/sites" })}
          addSite={AddSite ? <AddSite /> : undefined}
        />
      ) : null}
    </>
  )

  if (coordinates) {
    const hits = cone.data ?? []
    const named = coordinates.cone
    return (
      <>
        <ListPage
          {...header}
          views={{ ...views, lead: <CoordinateSearchBar onSearch={(next) => setCoordinates({ cone: next })} onClose={() => setCoordinates(null)} /> }}
          table={{
            label: m.targets_coordinates(),
            rows: hits,
            columns: coordinateColumns(m, result.pending),
            getRowId: (h) => h.candidate.id,
            onRowClick: (h) => void result.act(hitResult(h)),
            rowLabel: (h) => h.candidate.designation,
            loading: cone.isLoading,
            error: cone.error ? { message: readFailureText(m, cone.error), onRetry: () => void cone.refetch() } : undefined,
            toolbar: { matchCount: hits.length },
            empty: named ? <EmptyState icon={Crosshair} title={m.targets_coordinates_none({ radius: formatDegrees(named.radiusDeg, 2) })} action={null} /> : <EmptyState icon={Crosshair} title={m.targets_coordinates()} action={null} />,
            columnsId: "targets-coordinates",
          }}
        />
        {dialogs}
      </>
    )
  }

  if (searching) {
    const found = results.data?.results ?? []
    return (
      <>
        <ListPage
          {...header}
          summary={results.data ? m.targets_caption_search({ query }) : undefined}
          table={{
            label: m.targets_caption_search({ query }),
            rows: found,
            columns: resultColumns(m, result.pending),
            getRowId: (r) => `${r.source}:${r.target.id}`,
            onRowClick: (r) => void result.act(r),
            rowLabel: (r) => r.target.designation,
            rowActions: (r) => [{ id: r.inMyTargets ? "open" : "favourite-add", label: r.inMyTargets ? m.verb_open() : m.targets_favourite_add(), run: () => result.act(r) }],
            loading: results.isLoading,
            error: results.error ? { message: readFailureText(m, results.error), onRetry: () => void results.refetch() } : undefined,
            toolbar: { matchCount: found.length },
            empty: <EmptyState icon={Search} title={m.targets_no_match({ query })} action={null} />,
            columnsId: "targets-search",
          }}
        />
        {dialogs}
      </>
    )
  }

  if (planned) {
    const planError = plan.error ?? page.error ?? (projectId ? projectPlan.error : null)
    const scope = projectId ? (projectPlan.data ?? null) : null
    // Pending until the plan, the rows it is kept by and, with a Project, its goal gaps are read.
    const pending = !plan.data || !data || (projectId !== null && !scope)
    const nights = plan.data ? plannedNights(plan.data, kept, goalGaps(scope)) : null
    const retry = () => void (plan.error ? plan.refetch() : page.error ? page.refetch() : projectPlan.refetch())
    const emptyTitle = (review: PlanCalendarReview_Serialize) =>
      review.planned.length === 0 ? m.targets_planned_empty() : m.targets_none_suitable()
    const plannedBody = planError ? (
      <ActionError message={readFailureText(m, planError)} onRetry={retry} />
    ) : pending || !plan.data || !nights ? (
      <TableSkeleton rows={2} columns={PLAN_NIGHTS} label={m.common_loading()} />
    ) : plan.data.planned.length === 0 || (kept && nights.every((n) => n.lines.length === 0)) ? (
      <EmptyState
        icon={CalendarClock}
        title={emptyTitle(plan.data)}
        action={plan.data.planned.length === 0 ? <ActionButton action={{ id: "plan-my-targets", label: m.project_search_my_targets(), run: () => setParams({ ...viewSearch("my"), saved: undefined }) }} /> : null}
      />
    ) : (
      <PlannedCalendar label={m.targets_planned_windows()} nights={nights} onOpenTarget={openTarget} />
    )
    return (
      <>
        <DetailPage
          title={header.title}
          status={header.context}
          actions={header.actions}
          views={header.views}
          notice={header.notice}
          sections={[{ id: "planned-calendar", title: scope ? m.targets_caption_project({ name: scope.projectName }) : m.targets_planned_windows(), content: plannedBody }]}
        />
        {dialogs}
      </>
    )
  }

  const sort = state.sort ? { columnId: state.sort.column === "fit" && data?.rigs[0] ? `fit:${data.rigs[0].equipmentId}` : state.sort.column, direction: state.sort.descending ? ("desc" as const) : ("asc" as const) } : null
  // A built-in preset states its definition while it is on (PLAN-TGT-FR-09), worded from the catalogue by id.
  const summary = data ? [listSummary(m, data, projectName), state.preset ? presetDefinition(m, state.preset) : null].filter(Boolean).join(" · ") || undefined : undefined
  return (
    <>
      <ListPage
        {...header}
        summary={summary}
        table={{
          label: m.nav_targets(),
          rows: shown,
          columns,
          getRowId: (v) => v.row.target.id,
          onRowClick: (v) => activate(v.row),
          rowLabel: (v) => v.row.target.designation,
          rowActions,
          sort,
          onSortChange: (next) => {
            const column = sortColumn(next.columnId)
            if (column) setParams({ sort: sortParam({ column, descending: next.direction === "desc" }), saved: undefined })
          },
          loading: page.isLoading,
          error: page.error ? { message: readFailureText(m, page.error), onRetry: () => void page.refetch() } : undefined,
          toolbar: {
            select: {
              label: m.targets_rig(),
              value: state.rigs.kind === "rig" ? state.rigs.equipmentId : state.rigs.kind,
              options: [
                { value: "none", label: m.targets_rig_none() },
                ...(projectId ? [{ value: "project", label: m.targets_project_rigs_plain() }] : []),
                ...(equipment.data ?? []).map((rig) => ({ value: rig.id, label: rig.name })),
              ],
              onChange: (value) => setParams({ rig: value === "none" ? undefined : value }),
            },
            matchCount: data?.total ?? 0,
          },
          empty: emptyState(m, { data, filtered: filterActive, lookup: query.length >= MIN_QUERY ? () => setParams({ lookup: "1" }) : null, setParams }),
          columnsId: "targets",
          stickyFirstColumn: true,
        }}
      />
      {dialogs}
    </>
  )
}

/** The search field's text: typing updates it at once, and the URL (and so the search) after a pause. */
function useSearchBox(fromUrl: string, commit: (q: string) => void) {
  const m = useMessages()
  const [text, setText] = useState(fromUrl)
  const typed = useRef(fromUrl)
  // A query that did not come from typing here (Clear, Back, the palette) replaces the field.
  useEffect(() => {
    if (fromUrl !== typed.current) {
      typed.current = fromUrl
      setText(fromUrl)
    }
  }, [fromUrl])
  const commitRef = useRef(commit)
  commitRef.current = commit
  useEffect(() => {
    if (text === typed.current) return
    const timer = window.setTimeout(() => {
      typed.current = text
      commitRef.current(text)
    }, SEARCH_DELAY_MS)
    return () => window.clearTimeout(timer)
  }, [text])
  return { label: m.targets_filter_search_label(), value: text, onChange: setText }
}

/** A list row as the search-result action takes it: a saved Target from the library, else a bundled catalogue entry. */
function asResult(row: TargetRow_Serialize): TargetsSearchResult {
  return { target: row.target, source: row.saved ? "library" : "catalogue", favourite: row.favourite, inMyTargets: row.inMyTargets, matchedAlias: null }
}

/** The Project the list is for and, past one page, how many rows are on it; the bar holds the count. */
function listSummary(m: Messages, data: TargetsPage_Serialize, projectName: string | null): string {
  const partial = data.total > data.rows.length ? m.targets_count_partial({ shown: formatCount(data.rows.length), total: formatCount(data.total) }) : null
  return [projectName ? m.targets_caption_project({ name: projectName }) : null, partial].filter(Boolean).join(" · ")
}

/** The page's one standing notice: a failed add (with Retry), a refused preset write, no planning site or criteria, or the online lookup left out. */
function pageNotice(
  m: Messages,
  input: {
    result: ReturnType<typeof useResultAction>
    presetFailure: ReturnType<typeof usePresetWrites>["failure"]
    dismissPreset: () => void
    page: TargetsPage_Serialize | undefined
    simbadSkipped: boolean
    onAddSite: () => void
    /** The add-site overlay, where the shell supplies one: the page keeps its place. */
    addSite?: ReactNode
  },
): PageNotice | null {
  const { result } = input
  if (result.failed) {
    const failed = result.failed
    const retry: Action = { id: "retry-add", label: m.verb_retry(), run: () => result.act(failed.result) }
    return {
      tone: "warning",
      title: m.targets_add_failed({ name: failed.result.target.designation }),
      detail: failureMessage(m, failed.failure),
      actions: (
        <>
          <ActionButton action={retry} />
          <ActionButton action={{ id: "dismiss-add", label: m.verb_dismiss(), run: result.dismiss }} />
        </>
      ),
    }
  }
  if (input.presetFailure)
    return {
      tone: "warning",
      title: m.targets_preset_failed(),
      detail: failureMessage(m, input.presetFailure),
      actions: <ActionButton action={{ id: "dismiss-preset", label: m.verb_dismiss(), run: input.dismissPreset }} />,
    }
  if (input.page?.planningUnavailable === "no_site")
    return { tone: "info", title: m.targets_add_site_in_settings(), actions: input.addSite ?? <ActionButton action={{ id: "add-site", label: m.tonight_add_site(), run: input.onAddSite }} /> }
  if (input.simbadSkipped) return { tone: "offline", title: m.targets_lookup_not_searched() }
  return null
}

function emptyState(m: Messages, input: { data: TargetsPage_Serialize | undefined; filtered: boolean; lookup: (() => void) | null; setParams: (patch: SearchParams) => void }) {
  const { data, setParams } = input
  if (data?.needsCatalogueOrPreset)
    return <EmptyState icon={Telescope} title={m.targets_choose_catalogue()} action={<ActionButton action={{ id: "browse-messier", label: m.targets_browse_messier(), run: () => setParams({ cat: "messier" }) }} />} />
  // Clear filters lives in the bar only; with a search the empty list offers the online lookup.
  if (input.filtered) {
    const lookup = input.lookup
    return <EmptyState icon={Crosshair} title={m.targets_none_suitable()} action={lookup ? <ActionButton action={{ id: "lookup", label: m.targets_filter_lookup(), run: lookup }} /> : null} />
  }
  return (
    <EmptyState
      icon={Crosshair}
      title={m.targets_empty()}
      action={<ActionButton action={{ id: "browse", label: m.targets_browse_catalogues(), run: () => setParams({ ...viewSearch("browse"), cat: "messier" }) }} />}
    />
  )
}

/** The row's designation, saying so while its open-or-add action runs. */
function designationCell(m: Messages, designation: string, busy: boolean): string {
  return busy ? `${designation} · ${m.common_loading()}` : designation
}

/** The Favourite column's star (PLAN-TGT-FR-17), the same in the list and the search results. */
function favouriteMark(m: Messages, favourite: boolean) {
  return favourite ? <Star role="img" aria-label={m.targets_favourite()} className="size-3.5 fill-warning text-warning" /> : null
}

function targetColumns(m: Messages, state: TargetsState, data: TargetsPage_Serialize | undefined, darkness: Darkness, pending: string | null, curves: PlanMoonAvoidance | null): Column<RowView>[] {
  // The library ordered the rows for the requested sort; the table keeps that order.
  const order = (v: RowView) => (state.sort?.descending ? -v.position : v.position)
  const basis = data?.basis ?? null
  const night = basis?.night ?? null
  const unknown = (row: TargetRow_Serialize) => <Unknown reason={row.unknownReason} label="–" />
  const columns: Column<RowView>[] = [
    {
      id: "favourite",
      header: m.targets_favourite(),
      sortValue: order,
      cell: (v) => favouriteMark(m, v.row.favourite),
    },
    { id: "designation", header: m.targets_designation(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: order, cell: (v) => designationCell(m, v.row.target.designation, pending === v.row.target.id) },
  ]
  if (state.view === "browse")
    columns.push({
      id: "mine",
      header: m.targets_in_my_targets(),
      static: true,
      cell: (v) => (v.row.inMyTargets ? <Check role="img" aria-label={m.targets_in_my_targets()} className="size-3.5 text-success" /> : null),
    })
  columns.push(
    { id: "type", header: m.targets_type(), truncate: true, sortValue: order, cell: (v) => v.row.target.objectType },
    // The library sorts Altitude by the peak, as Max alt.
    { id: "altitude", header: m.tonight_altitude(), sortValue: order, cell: (v) => altitudeCell(basis, data?.criteria.values.minAltitudeDeg ?? null, darkness, v.row) },
    { id: "max_alt", header: m.targets_max_alt(), wrapHeader: true, align: "right", sortValue: order, cell: (v) => (v.row.maxAltitudeDeg === null ? unknown(v.row) : formatDegrees(v.row.maxAltitudeDeg, 0)) },
    { id: "lunar", header: m.tonight_lunar(), wrapHeader: true, align: "right", hideable: true, sortValue: order, cell: (v) => (v.row.lunarSeparationDeg === null ? unknown(v.row) : formatDegrees(v.row.lunarSeparationDeg, 0)) },
    { id: "img_time", header: m.tonight_img_time(), wrapHeader: true, align: "right", sortValue: order, cell: (v) => imgTimeText(m, v.row) ?? unknown(v.row) },
    // shortcut: the badge strip clips at 1280 px so Projects, Sessions and Captured stay in view; wrap or a chip count if clipped grades matter.
    { id: "filters", header: m.domain_suitable_filters(), truncate: true, sortValue: order, cell: (v) => filtersCell(m, v.row, data, curves) },
  )
  for (const rig of data?.rigs ?? []) {
    columns.push({
      id: `fit:${rig.equipmentId}`,
      header: (data?.rigs.length ?? 0) > 1 ? m.targets_fit_rig({ rig: rig.name }) : m.targets_fit(),
      sortValue: order,
      cell: (v) => {
        const fit = v.row.fit.find((f) => f.equipmentId === rig.equipmentId)?.fit
        if (!fit) return "–"
        const words = fitText(m, fit)
        return words.unknown ? <UnknownValue label="–" reason={words.text} /> : words.text
      },
    })
  }
  columns.push(
    { id: "projects", header: m.nav_projects(), truncate: true, hideable: true, sortValue: order, cell: (v) => (v.row.projects.length > 0 ? formatList(v.row.projects.map((p) => p.name)) : "–") },
    { id: "opposition", header: m.tonight_opposition(), hideable: true, sortValue: order, cell: (v) => (v.row.nextOpposition ? oppositionText(v.row.nextOpposition, night) : unknown(v.row)) },
    { id: "sessions", header: m.nav_sessions(), align: "right", hideable: true, sortValue: order, cell: (v) => (v.row.sessions > 0 ? formatCount(v.row.sessions) : "–") },
    { id: "captured", header: m.coverage_captured(), truncate: true, hideable: true, sortValue: order, cell: (v) => capturedText(m, v.row.captured) ?? "–" },
  )
  // shortcut: tighter cell padding (px-2, not the table's px-3) fits Lunar and Opposition with Captured in view at 1280 px; a wider default set needs a column-width budget or the Columns menu.
  return columns.map((column) => ({ ...column, className: "px-2" }))
}

/** The row's altitude across the page's night from the library's samples, darkness shaded and the criteria's altitude limit dashed; unknown with the row's reason without them. */
function altitudeCell(basis: TargetsBasis_Serialize | null, limit: number | null, darkness: Darkness, row: TargetRow_Serialize) {
  const unknown = <Unknown reason={row.unknownReason} label="–" />
  if (!basis) return unknown
  const grid = sparkNight(basis, row.altitudeSamplesDeg.length)
  const sky = sparkOf(grid, darkness, row)
  if (!sky || limit === null) return unknown
  return (
    <>
      <AltitudeSpark night={grid} sky={sky} darkness={darkness} minAltitudeDeg={limit} timeZone={basis.timeZone} />
      <br />
      <MoonPenaltyNight series={row.moonPenalty} darkness={darkness} timeZone={basis.timeZone} />
    </>
  )
}

/** Why this guidance first, then each band graded for the night and the library's recommendation, which opens its explanation; unknown with the row's reason. The strip clips at its end, so the trigger leads, as an icon that fits the narrowest Filters column at 1280 px. */
function filtersCell(m: Messages, row: TargetRow_Serialize, data: TargetsPage_Serialize | undefined, curves: PlanMoonAvoidance | null) {
  if (row.bands.length === 0) return <Unknown reason={row.unknownReason} label="–" />
  return (
    <>
      {curves ? (
        // The trigger sits in a row that activates on click: keep its clicks and keys off the row.
        <span onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
          <WhyGuidance compact m={m} bands={row.bands.map((b) => b.band)} curves={curves} />{" "}
        </span>
      ) : null}
      <GradeBadges grades={bandGrades(row.bands)} />
      {row.recommendation ? <> <RecommendationExplained row={row} recommendation={row.recommendation} data={data} /></> : null}
    </>
  )
}

/** The recommendation badge as a button that opens, in place, the Moon and the separations the library compared (FR-012). */
function RecommendationExplained({ row, recommendation, data }: { row: TargetRow_Serialize; recommendation: Recommendation; data: TargetsPage_Serialize | undefined }) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const moon = data?.moon ?? null
  const separation = row.lunarSeparationDeg
  const label = m.targets_explain_label({ recommendation: recommendationText(m, recommendation) })
  return (
    <ListPopover open={open} onOpenChange={setOpen} trigger={{ label, content: <RecommendationBadge recommendation={recommendation} />, size: "sm" }} side="bottom" align="start" width="sm">
      <ListRows dense>
        {moon && moon.illumination !== null && moon.ageDays !== null ? (
          <ListOperationRow><span>{m.targets_explain_moon({ illumination: formatDecimal(moon.illumination * 100, 0), age: formatDecimal(moon.ageDays, 1) })}</span></ListOperationRow>
        ) : null}
        <ListOperationRow><span>{separation === null ? m.targets_explain_row_unknown() : m.targets_explain_row({ separation: formatDegrees(separation, 0) })}</span></ListOperationRow>
        {(data?.bandSeparations ?? []).map((b) => (
          <ListOperationRow key={b.band}><span>
            {b.usableLimit !== null ? m.targets_explain_band_usable({ band: b.band, limit: formatMultiplier(b.usableLimit) }) : b.requiredSeparationDeg === null ? m.targets_explain_band_unknown({ band: b.band }) : m.targets_explain_band({ band: b.band, required: formatDegrees(b.requiredSeparationDeg, 0) })}
          </span></ListOperationRow>
        ))}
      </ListRows>
    </ListPopover>
  )
}

const SOURCE_WORDS: Record<TargetsSearchSource, (m: Messages) => string> = {
  my_targets: (m) => m.project_search_my_targets(),
  library: (m) => m.targets_source_library(),
  catalogue: (m) => m.target_source_catalogue(),
  simbad: (m) => m.targets_source_simbad(),
  sesame: (m) => m.targets_source_sesame(),
}

function resultColumns(m: Messages, pending: string | null): Column<TargetsSearchResult>[] {
  return [
    { id: "designation", header: m.targets_designation(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (r) => r.target.designation, cell: (r) => designationCell(m, r.target.designation, pending === r.target.id) },
    { id: "favourite", header: m.targets_favourite(), static: true, cell: (r) => favouriteMark(m, r.favourite) },
    { id: "name", header: m.home_column_name(), truncate: true, sortValue: (r) => r.target.commonName ?? r.matchedAlias, cell: (r) => r.target.commonName ?? r.matchedAlias ?? "–" },
    { id: "type", header: m.targets_type(), truncate: true, sortValue: (r) => r.target.objectType, cell: (r) => r.target.objectType },
    { id: "source", header: m.targets_source(), sortValue: (r) => SOURCE_WORDS[r.source](m), cell: (r) => SOURCE_WORDS[r.source](m) },
    {
      id: "mine",
      header: m.targets_in_my_targets(),
      static: true,
      cell: (r) => (r.inMyTargets ? <Check role="img" aria-label={m.targets_in_my_targets()} className="size-3.5 text-success" /> : null),
    },
  ]
}

/** Each subject Target's unmet goals, its panels' included; empty without a Project. */
function goalGaps(scope: ProjectPlanning_Serialize | null): Map<string, number> {
  const unmet = (gaps: { met: boolean }[]) => gaps.filter((g) => !g.met).length
  return new Map((scope?.subjects ?? []).map((s) => [s.targetId, unmet(s.gaps) + s.panels.reduce((sum, p) => sum + unmet(p.gaps), 0)]))
}

/** One planned window: a Planned Target's window as the plan review lists it. */
interface PlanRow {
  targetId: string
  designation: string
  window: ObservingWindow_Serialize
}

/** Every window of every Planned Target, in time order. */
function planWindows(review: { snapshots: { targetId: string; designation: string; windows: ObservingWindow_Serialize[] }[] } | undefined): PlanRow[] {
  const rows = (review?.snapshots ?? []).flatMap((s) => s.windows.map((window) => ({ targetId: s.targetId, designation: s.designation, window })))
  return rows.sort((a, b) => a.window.startUtc.localeCompare(b.window.startUtc))
}
