/**
 * Add sessions… (066 VSEL-FR-03 to 09, J21 S3-S8): a picker over the
 * Library's picker read (`project_session_picker`): the Project's suggestions
 * first, then sessions of another rig or Target, in the read's order. Each row
 * carries its reason, its frames, its geometry evidence (separation, overlap,
 * field of view with provenance, Position unknown), the group an add would put
 * it in and what the add brings onto the Project (a rig, a Target). Filters
 * change the rows shown, never the selection; Select matching adds the rows
 * shown. The sky coverage view and the table share one highlighted session.
 * The summary counts included frames by channel, by group and for the Project,
 * and names the unresolved inputs instead of counting their last-observed
 * frames.
 *
 * Adding goes through the explicit add the Suggestions table uses: each row
 * carries the admission basis it was read at, so a session that moved since
 * is refused.
 */
import { useQueries, useQuery } from "@tanstack/react-query"
import { Plus } from "lucide-react"
import { type ReactNode, useState } from "react"
import { type ActionResult, type Availability, type ConfirmAndAdded, failureOf, type InputKind, type PickerRow as ReadRow, type ProjectSuggestion } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useCalibrationAnswer, useReconnect } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import type { Action, Column, Facet, MenuItem } from "@/components/app/contracts"
import { FilterChips, KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { SwitchField } from "@/components/app/fields"
import { FilterControls, useFacetChips } from "@/components/app/filter-bar"
import { FormDialog } from "@/components/app/form-dialog"
import { CurrentLink, useFollowLink } from "@/components/app/links"
import { readFailureMessage } from "@/components/app/run-result"
import { StatusBadge } from "@/components/app/status"
import { sessionLabel } from "@/components/domain/session-label"
import { formatCount, formatList, formatDegrees, formatDuration, formatExposure, formatNight, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { pickerSummary, type Totals } from "./picker-summary"
import { PickerSky } from "./picker-sky"
import { ConfirmableSessions } from "./session-picker-confirmable"
import { EXPANDED_FACETS, RANGE_KEYS, type RangeKey, integrationS, MISSING_OBJECT, type PickerFilters, type PickerRow, pickerActions, pickerReads, pickerRow, selectMatching } from "./session-picker-model"
import { startText } from "@/lib/capture-time"
import { locationsQuery } from "./queries"

/** What an add sends for a session: the Target the user saw and the basis the row was read at. */
export type PickerAdd = Pick<ProjectSuggestion, "sessionId" | "targetId" | "basis" | "decisionRevision">

export interface SessionPickerProps {
  projectId: string
  projectName: string
  /** Why nothing can be added now (a Closed Project, no subject or rig), or null. */
  unavailable: string | null
  add: (rows: PickerAdd[]) => Promise<ActionResult<unknown>>
  /** Confirms the suggested rig of these sessions, then adds what stands Ready (F-26). */
  confirmAndAdd: (sessions: string[]) => Promise<ActionResult<ConfirmAndAdded>>
  /** Sky coverage on or off: one state shared with the Project's Sessions step. */
  sky: boolean
  onSky: (on: boolean) => void
  onClose: () => void
}

/** Every unsettled kind at once ("Choose its bias and flats first"), so one read names all the answers still owed. */
export function chooseFirst(m: Messages, kinds: readonly InputKind[]): string {
  const names = kinds.flatMap((k) => (k === "bias" ? [m.domain_join_kind_bias()] : k === "dark" ? [m.domain_join_kind_darks()] : k === "flat" ? [m.domain_join_kind_flats()] : []))
  return names.length === 0 ? m.domain_join_choose_flats() : m.domain_join_choose_kinds({ kinds: formatList(names) })
}

function blockerText(m: Messages, row: Pick<ReadRow, "blockers">): string | null {
  const blocker = row.blockers[0]
  if (!blocker) return null
  switch (blocker.blocker) {
    case "calibration_unsettled":
      return chooseFirst(m, blocker.kinds)
    case "project_locked":
      return m.project_closed()
    case "superseded":
      return m.project_blocker_superseded()
    case "not_ready":
      return m.project_blocker_not_ready()
    case "rig_mismatch":
      return m.project_blocker_rig_mismatch()
  }
}

export function availabilityBadge(availability: Availability): ReactNode {
  const value = availability === "available" ? "available" : availability === "offline" ? "offline" : availability === "retired" ? "retired" : availability === "missing" ? "absent" : "unreadable"
  return <StatusBadge kind="availability" value={value} />
}

function totalsText(t: Totals): string {
  return t.seconds === null ? formatCount(t.frames) : `${formatCount(t.frames)} · ${formatDuration(t.seconds)}`
}

export function SessionPicker(props: SessionPickerProps) {
  const m = useMessages()
  const picker = useQuery(libraryQuery("projectSessionPicker", props.projectId))
  const reads = picker.data?.rows ?? []
  const details = useQueries({ queries: reads.map((r) => libraryQuery("librarySession", r.sessionId)) })
  const centreTarget = reads[0]?.targetId
  const target = useQuery({ ...libraryQuery("targetsGet", centreTarget ?? "", null), enabled: centreTarget !== undefined })
  const locations = useQuery(locationsQuery())
  // The read's order stands: suggestions first, then geometry evidence, Position unknown last.
  const state = pickerReads(picker, details, (read, { detail }) =>
    pickerRow({ read, detail, label: sessionLabel(m, detail.summary.session), blocked: blockerText(m, read) ?? (detail.summary.availability === "retired" ? m.status_retired() : null) }),
  )
  const ordered = state.rows
  const failed = state.status === "error" ? state.error : null
  const retry = () => {
    if (picker.error) void picker.refetch()
    for (const d of details) if (d.error) void d.refetch()
  }
  const loading = state.status === "pending"
  const rigNames = new Map(ordered.map((r) => [r.rigId, r.rigName]))
  const rigName = (rigId: string) => rigNames.get(rigId) ?? rigId

  const [filters, setFilters] = useState<PickerFilters>({})
  const [search, setSearch] = useState("")
  const [selected, setSelected] = useState<string[]>([])
  const [highlighted, setHighlighted] = useState<string | null>(null)
  const { sky, onSky: setSky } = props
  const [more, setMore] = useState(false)
  const { matching, shown, submit, outside, ...hold } = pickerActions(state, selected, filters, search)
  const summary = pickerSummary(submit)

  const values = (pick: (r: PickerRow) => string | null, label: (v: string) => string = (v) => v) => {
    const counts = new Map<string, number>()
    for (const r of ordered) {
      const v = pick(r)
      if (v !== null) counts.set(v, (counts.get(v) ?? 0) + 1)
    }
    return [...counts].sort(([a], [b]) => a.localeCompare(b, undefined, { numeric: true })).map(([value, count]) => ({ value, label: label(value), count }))
  }
  const locationName = (id: string) => locations.data?.find((l) => l.location.id === id)?.location.name ?? id
  const facet = (id: string, label: string, options: Facet["options"]): Facet => ({ id, label, kind: "multi", options, value: (filters[id] as string[] | undefined) ?? [] })
  // One range control per quantity; the filters keep its two bounds apart ("<key>From", "<key>To").
  const range = (key: RangeKey, label: string, bounds: [string, string], options: Facet["options"]): Facet => ({
    id: `${key}-range`,
    label,
    kind: "range",
    bounds,
    options,
    value: [(filters[`${key}From`] as string | undefined) ?? "", (filters[`${key}To`] as string | undefined) ?? ""],
  })
  const starts = values((r) => r.startAt, (v) => startText(v))
  const exposures = values((r) => (r.exposureS === null ? null : String(r.exposureS)), (v) => formatExposure(Number(v)))
  const main: Facet[] = [
    facet("night", m.run_col_night(), values((r) => r.night, (v) => formatNight(v))),
    facet("channel", m.run_col_channel(), values((r) => r.channel)),
    facet("exposure", m.session_column_exposure(), exposures),
    range("start", m.project_add_col_start(), [m.project_add_start_from(), m.project_add_start_to()], starts),
    range("exposure", m.session_column_exposure(), [m.project_add_exposure_from(), m.project_add_exposure_to()], exposures),
    facet("quality", m.session_column_quality(), [
      { value: "usable", label: m.status_usable() },
      { value: "unusable", label: m.status_unusable() },
      { value: "unreviewed", label: m.status_unreviewed() },
    ]),
    facet("calibration", m.sessions_filter_needs_calibration(), [{ value: "unsettled", label: m.sessions_filter_needs_calibration() }]),
    facet("location", m.home_column_location(), [...new Set(ordered.flatMap((r) => r.locationIds))].map((id) => ({ value: id, label: locationName(id) }))),
    facet("availability", m.session_column_availability(), values((r) => r.availability)),
    facet("object", m.session_field_object(), [
      { value: "present", label: m.project_add_with_object() },
      { value: MISSING_OBJECT, label: m.palette_session_missing_object() },
    ]),
  ]
  const expanded: Record<(typeof EXPANDED_FACETS)[number], Facet> = {
    gain: facet("gain", m.session_field_gain(), values((r) => (r.gain === null ? null : String(r.gain)))),
    offset: facet("offset", m.session_field_offset(), values((r) => (r.offset === null ? null : String(r.offset)))),
    binning: facet("binning", m.domain_criterion_binning(), values((r) => (r.binning === null ? null : String(r.binning)))),
    temperature: facet("temperature", m.domain_criterion_temperature(), values((r) => (r.temperatureC === null ? null : String(r.temperatureC)))),
    rig: facet("rig", m.project_col_rig(), values((r) => r.rigId, rigName)),
  }
  // A compact bar: search and the three key facets; "More filters" reveals the rest (ranges, calibration, location, availability, OBJECT, the expanded set).
  const keyFacets = main.filter((f) => ["night", "channel", "quality"].includes(f.id))
  const moreFacets = [...main.filter((f) => !["night", "channel", "quality"].includes(f.id)), ...EXPANDED_FACETS.map((id) => expanded[id])]
  const rowsOfFacets = [keyFacets, ...(more ? [moreFacets.slice(0, 7), moreFacets.slice(7)] : [])]
  const onFacets = (patch: PickerFilters) =>
    setFilters((f) => {
      const next = { ...f }
      for (const [id, value] of Object.entries(patch)) {
        const key = RANGE_KEYS.find((k) => id === `${k}-range`)
        if (key === undefined) next[id] = value
        else [next[`${key}From`], next[`${key}To`]] = Array.isArray(value) ? [value[0] ?? "", value[1] ?? ""] : ["", ""]
      }
      return next
    })
  const searchControl = { label: m.project_col_session(), value: search, onChange: setSearch }
  const chips = useFacetChips({ search: searchControl, facets: { items: [...main, ...EXPANDED_FACETS.map((id) => expanded[id])], onChange: onFacets }, matchCount: matching.length })

  const evidence = (r: PickerRow): string => {
    // A known field names its provenance even when no sky angle yields a footprint; "Pointing only" means no field.
    if (r.field) return r.field.kind === "equipment" ? m.project_add_fov_equipment() : m.project_add_fov_header()
    if (r.pointing) return m.project_add_pointing_only()
    return m.project_search_position_unknown()
  }
  const columns: Column<PickerRow>[] = [
    {
      id: "session",
      header: m.project_col_session(),
      rowHeader: true,
      truncate: true,
      sortValue: (r) => r.label,
      cell: (r) => (
        <>
          <span>{r.label}</span>
          <br />
          <small className="text-muted-foreground">{r.blocked ?? m.domain_candidate_reason({ target: r.targetName, rig: r.rigName })}</small>
          {r.addsRig ? (
            <>
              <br />
              <small className="text-muted-foreground">{m.project_add_adds_rig({ rig: r.rigName })}</small>
            </>
          ) : null}
          {r.addsTarget ? (
            <>
              <br />
              <small className="text-muted-foreground">{m.project_add_adds_target({ target: r.targetName })}</small>
            </>
          ) : null}
        </>
      ),
    },
    { id: "start", header: m.project_add_col_start(), cell: (r) => startText(r.startAt), sortValue: (r) => r.startAt },
    { id: "channel", header: m.run_col_channel(), cell: (r) => r.channel ?? "–", sortValue: (r) => r.channel },
    { id: "exposure", header: m.session_column_exposure(), cell: (r) => (r.exposureS === null ? "–" : formatExposure(r.exposureS)), sortValue: (r) => r.exposureS, align: "right" },
    {
      id: "frames",
      header: m.run_col_frames(),
      cell: (r) => (
        <>
          <span>{formatCount(r.verifiedFrames)}</span>
          {r.lastObservedFrames > 0 ? (
            <>
              <br />
              <small className="text-muted-foreground">{m.project_add_last_observed({ count: r.lastObservedFrames, n: formatCount(r.lastObservedFrames) })}</small>
            </>
          ) : null}
        </>
      ),
      sortValue: (r) => r.verifiedFrames,
      align: "right",
    },
    { id: "integration", header: m.run_col_integration(), cell: (r) => { const s = integrationS(r, r.verifiedFrames); return s === null ? "–" : formatDuration(s) }, sortValue: (r) => integrationS(r, r.verifiedFrames), align: "right" },
    { id: "availability", header: m.session_column_availability(), cell: (r) => availabilityBadge(r.availability), sortValue: (r) => r.availability },
    { id: "distance", header: m.run_col_distance(), cell: (r) => (r.distanceDeg === null ? "–" : formatDegrees(r.distanceDeg, 2)), sortValue: (r) => r.distanceDeg, align: "right" },
    { id: "footprint", header: m.project_add_col_footprint(), cell: evidence, sortValue: (r) => (r.footprint ? 0 : r.pointing ? 1 : 2) },
    { id: "overlap", header: m.project_add_col_overlap(), cell: (r) => (r.overlapPercent === null ? "–" : `${numberText(Math.round(r.overlapPercent))} %`), sortValue: (r) => r.overlapPercent, align: "right" },
    { id: "joins", header: m.project_add_col_joins(), cell: (r) => joinsText(m, r), sortValue: (r) => r.joins.name },
  ]
  const provenance = (r: PickerRow) => {
    const f = r.field
    const items = [
      f ? { label: m.project_add_col_footprint(), value: `${formatDegrees(f.widthDeg, 2)} × ${formatDegrees(f.heightDeg, 2)}`, source: f.kind === "equipment" ? m.project_add_fov_equipment() : m.project_add_fov_header() } : { label: m.project_add_col_footprint(), value: evidence(r) },
      { label: m.session_field_object(), value: r.object ?? m.palette_session_missing_object() },
      { label: m.session_field_gain(), value: r.gain === null ? "–" : numberText(r.gain) },
      { label: m.session_field_offset(), value: r.offset === null ? "–" : numberText(r.offset) },
      { label: m.domain_criterion_temperature(), value: r.temperatureC === null ? "–" : `${numberText(r.temperatureC)} °C` },
    ]
    return <KeyValueList items={items} columns={2} />
  }

  const follow = useFollowLink()
  const Reconnect = useReconnect()
  const CalibrationAnswer = useCalibrationAnswer()
  const [reconnecting, setReconnecting] = useState<{ locationId: string; n: number } | null>(null)
  // VSEL-FR-09: an input without a live copy offers reconnect (not when retired), locate a copy, or removing it explicitly.
  const [answering, setAnswering] = useState<string | null>(null)
  const rowActions = (r: PickerRow): MenuItem[] => {
    // F-40: a session that waits on calibration answers takes them in an overlay, every kind at once.
    if (r.read.blockers.some((b) => b.blocker === "calibration_unsettled")) return [{ id: "answer-calibration", label: CalibrationAnswer ? m.project_add_calibration_answer_ellipsis() : m.project_open_session(), opensDialog: CalibrationAnswer !== null, run: () => (CalibrationAnswer ? setAnswering(r.sessionId) : follow({ to: "/sessions/$sessionId", params: { sessionId: r.sessionId } })) }]
    if (r.availability === "available") return []
    const locate: Action = { id: "locate", label: m.project_add_locate(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: r.sessionId } }) }
    const reconnect: Action = { id: "reconnect", label: m.project_add_reconnect(), run: () => (Reconnect && r.locationIds[0] ? setReconnecting((c) => ({ locationId: r.locationIds[0]!, n: (c?.n ?? 0) + 1 })) : follow({ to: "/settings/locations", search: r.locationIds[0] ? { locationId: r.locationIds[0] } : {} })) }
    const remove: Action = { id: "remove", label: m.project_remove(), run: () => setSelected(selected.filter((id) => id !== r.sessionId)) }
    return [...(r.availability === "retired" ? [] : [reconnect]), locate, ...(selected.includes(r.sessionId) ? [remove] : [])]
  }
  const holdText = (h: NonNullable<typeof hold.add>): string =>
    h === "failed" ? m.home_read_failed() : h === "loading" ? m.common_loading() : h === "none" ? m.project_add_select_none() : m.project_blocker_superseded()
  const selectMatchingAction: Action = {
    id: "select-matching",
    label: m.project_add_select_matching(),
    unavailable: hold.selectMatching ? { action: m.actions_blocked({ action: m.project_add_select_matching() }), reason: holdText(hold.selectMatching), blockers: [] } : undefined,
    run: () => setSelected(selectMatching(selected, shown)),
  }
  const label = m.project_add_confirm({ count: submit.length, n: formatCount(submit.length) })
  const blocked = props.unavailable ?? (hold.add ? holdText(hold.add) : null)
  const confirm: Action = {
    id: "add-picked",
    label,
    kind: "primary",
    icon: Plus,
    unavailable: blocked ? { action: m.actions_blocked({ action: label }), reason: blocked, blockers: [] } : undefined,
    run: () => props.add(submit.map((r) => r.read)),
  }
  const at = target.data?.row.target.coordinates
  const centre = at && at.raDeg !== null && at.decDeg !== null ? { ra: at.raDeg, dec: at.decDeg } : null

  return (
    <FormDialog open onOpenChange={(next) => !next && props.onClose()} title={m.project_add_sessions_title({ name: props.projectName })} size="xl" confirm={confirm}>
      <SwitchField label={m.project_add_sky()} checked={sky} onChange={setSky} />
      <SwitchField label={m.project_add_more_filters()} checked={more} onChange={setMore} />
      {rowsOfFacets.map((items, i) => (
        <FilterControls key={items[0]!.id} search={i === 0 ? searchControl : undefined} facets={{ items, onChange: onFacets }} />
      ))}
      <FilterChips {...chips} />
      {sky ? <PickerSky rows={shown} centre={centre} selected={selected} highlighted={highlighted} onHighlight={setHighlighted} /> : null}
      <DataTable
        label={m.project_add_sessions_title({ name: props.projectName })}
        rows={shown}
        columns={columns}
        getRowId={(r) => r.sessionId}
        rowLabel={(r) => r.label}
        loading={loading}
        error={failed ? { message: failureOf(failed) ? readFailureMessage(m, failureOf(failed)!) : m.home_read_failed(), onRetry: retry } : undefined}
        activeRowId={highlighted}
        onRowClick={(r) => setHighlighted(r.sessionId)}
        expand={{ render: provenance }}
        rowActions={rowActions}
        stickyFirstColumn
        selection={{
          selected,
          onChange: setSelected,
          rowLabel: (r) => r.label,
          isSelectable: (r) => r.blocked === null,
          countLabel: (count) => m.project_sessions_selected({ count }),
          onShowHidden: () => {
            setFilters({})
            setSearch("")
          },
          membership: true,
        }}
        toolbar={{
          actions: [selectMatchingAction, ...(selected.length > 0 ? [{ id: "clear-selection", label: m.selection_clear(), run: () => setSelected([]) }] : [])],
        }}
        empty={ordered.length === 0 ? <NoneReady /> : m.project_add_no_match()}
      />
      <ConfirmableSessions items={picker.data?.confirmable ?? []} confirmAndAdd={props.confirmAndAdd} unavailable={blocked} />
      <PickerSummaryList summary={summary} outside={outside} rigName={rigName} />
      {CalibrationAnswer && answering ? <CalibrationAnswer sessionId={answering} onClose={() => setAnswering(null)} /> : null}
      {Reconnect && reconnecting ? <Reconnect key={reconnecting.n} locationId={reconnecting.locationId} /> : null}
    </FormDialog>
  )
}

/** F-26: say what Ready means and where to get a session there, instead of a bare "none". */
function NoneReady() {
  const m = useMessages()
  return (
    <>
      <p>{m.project_add_none()}</p>
      <p>{m.project_add_none_hint()}</p>
      <CurrentLink to="/sessions">{m.project_add_none_link()}</CurrentLink>
    </>
  )
}

function joinsText(m: Messages, r: PickerRow): string {
  const name = r.joins.groupId === null ? m.project_add_joins_new({ name: r.joins.name }) : r.joins.name
  return r.joins.framingUnknown ? `${name} · ${m.project_framing_unknown()}` : name
}

function PickerSummaryList({ summary, outside, rigName }: { summary: ReturnType<typeof pickerSummary>; outside: number; rigName: (rigId: string) => string }) {
  const m = useMessages()
  const items = [
    ...summary.byChannel.map((c) => ({ label: c.channel ?? "–", value: totalsText(c.totals) })),
    ...summary.byRig.map((g) => ({ label: rigName(g.rigId), value: totalsText(g.totals) })),
    { label: m.project_add_total(), value: totalsText(summary.total) },
    ...(summary.unusable > 0 ? [{ label: m.status_unusable(), value: formatCount(summary.unusable) }] : []),
    ...(summary.unreviewed > 0 ? [{ label: m.status_unreviewed(), value: formatCount(summary.unreviewed) }] : []),
    {
      label: m.project_add_unresolved(),
      value:
        summary.unresolved.length === 0
          ? m.project_add_no_unresolved()
          : summary.unresolved.map((u) => `${u.row.label} · ${m.project_add_last_observed({ count: u.lastObserved, n: formatCount(u.lastObserved) })}`).join("; "),
    },
  ]
  return (
    <>
      {outside > 0 ? <p>{m.project_add_selected_outside({ n: formatCount(outside) })}</p> : null}
      <KeyValueList items={items} columns={2} />
    </>
  )
}
