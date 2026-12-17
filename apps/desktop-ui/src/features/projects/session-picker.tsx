/**
 * Add sessions… (066 VSEL-FR-03 to 09, J21 S3-S8): a picker over the
 * Project's suggestions, each with its reason, its frames and its geometry
 * evidence, nearest the Target first. Filters change the rows shown, never
 * the selection; Select matching adds the rows shown. The sky coverage view
 * and the table share one highlighted session. The summary counts included
 * frames by channel, by group and for the Project, and names the unresolved
 * inputs instead of counting their last-observed frames.
 *
 * Adding goes through the explicit add the Suggestions table uses: each row
 * carries the admission basis it was read at, so a session that moved since
 * is refused.
 */
import { useQueries, useQuery } from "@tanstack/react-query"
import { Plus } from "lucide-react"
import { type ReactNode, useState } from "react"
import type { ActionResult, Availability, ProjectSuggestion } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column, Facet, MenuItem } from "@/components/app/contracts"
import { FilterChips, KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { SwitchField } from "@/components/app/fields"
import { FilterControls, useFacetChips } from "@/components/app/filter-bar"
import { FormDialog } from "@/components/app/form-dialog"
import { useFollowLink } from "@/components/app/links"
import { StatusBadge } from "@/components/app/status"
import { formatCount, formatDateTime, formatDegrees, formatDuration, formatExposure, formatNight, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { pickerSummary, type Totals } from "./picker-summary"
import { PickerSky } from "./picker-sky"
import { EXPANDED_FACETS, filterRows, type Footprint, geometryOrder, hiddenSelected, integrationS, MISSING_OBJECT, type PickerFilters, type PickerRow, pickerRow, selectMatching } from "./session-picker-model"
import { locationsQuery, rigQuery } from "./queries"

export interface SessionPickerProps {
  projectName: string
  suggestions: readonly ProjectSuggestion[]
  /** The Target each subject id names, for its position. */
  targetOf: (subjectId: string) => string | null
  subjectName: (subjectId: string) => string
  rigName: (rigId: string) => string
  sessionName: (sessionId: string) => string
  /** The Project's group framings, which a footprint's overlap is measured against. */
  framings?: readonly Footprint[]
  /** Why nothing can be added now (a Closed Project, no subject or rig), or null. */
  unavailable: string | null
  add: (suggestions: ProjectSuggestion[]) => Promise<ActionResult<unknown>>
  onClose: () => void
}

function blockerText(m: Messages, s: ProjectSuggestion): string | null {
  const blocker = s.blockers[0]
  if (!blocker) return null
  switch (blocker.blocker) {
    case "calibration_unsettled": {
      const kind = blocker.kinds[0]
      return kind === "dark" ? m.domain_join_choose_darks() : kind === "bias" ? m.domain_join_choose_bias() : m.domain_join_choose_flats()
    }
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
  const { suggestions } = props
  const details = useQueries({ queries: suggestions.map((s) => libraryQuery("librarySession", s.sessionId)) })
  const rigIds = [...new Set(suggestions.map((s) => s.rigId))]
  const rigs = useQueries({ queries: rigIds.map((id) => rigQuery(id)) })
  const targetIds = [...new Set(suggestions.map((s) => props.targetOf(s.subjectId)).filter((id): id is string => id !== null))]
  const targets = useQueries({ queries: targetIds.map((id) => libraryQuery("targetsGet", id, null)) })
  const locations = useQuery(locationsQuery())
  const targetAt = (subjectId: string) => {
    const id = props.targetOf(subjectId)
    return id ? (targets[targetIds.indexOf(id)]?.data?.row.target.coordinates ?? null) : null
  }
  const rows: PickerRow[] = []
  suggestions.forEach((s, i) => {
    const detail = details[i]?.data?.detail
    if (!detail) return
    rows.push(
      pickerRow({
        suggestion: s,
        detail,
        label: props.sessionName(s.sessionId),
        rigName: props.rigName(s.rigId),
        subjectName: props.subjectName(s.subjectId),
        equipment: rigs[rigIds.indexOf(s.rigId)]?.data?.equipment,
        target: targetAt(s.subjectId),
        framings: props.framings,
        blocked: blockerText(m, s) ?? (detail.summary.availability === "retired" ? m.status_retired() : null),
      }),
    )
  })
  const loading = rows.length < suggestions.length && details.some((d) => d.isPending)
  const ordered = geometryOrder(rows)

  const [filters, setFilters] = useState<PickerFilters>({})
  const [search, setSearch] = useState("")
  const [selected, setSelected] = useState<string[]>([])
  const [highlighted, setHighlighted] = useState<string | null>(null)
  const [sky, setSky] = useState(false)
  const [more, setMore] = useState(false)
  const shown = filterRows(ordered, filters, search)
  const chosen = ordered.filter((r) => selected.includes(r.sessionId))
  // A selected session that left the suggestions, or became blocked, since it was ticked.
  const stale = selected.length - chosen.filter((r) => r.blocked === null).length
  const summary = pickerSummary(chosen)
  const outside = hiddenSelected(selected, shown)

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
  const bound = (id: string, label: string, options: Facet["options"]): Facet => ({ id, label, kind: "single", options, value: (filters[id] as string | undefined) ?? "" })
  const starts = values((r) => r.startAt, (v) => formatDateTime(v))
  const exposures = values((r) => (r.exposureS === null ? null : String(r.exposureS)), (v) => formatExposure(Number(v)))
  const main: Facet[] = [
    facet("night", m.run_col_night(), values((r) => r.night, (v) => formatNight(v))),
    facet("channel", m.run_col_channel(), values((r) => r.channel)),
    facet("exposure", m.session_column_exposure(), exposures),
    bound("startFrom", m.project_add_start_from(), starts),
    bound("startTo", m.project_add_start_to(), starts),
    bound("exposureFrom", m.project_add_exposure_from(), exposures),
    bound("exposureTo", m.project_add_exposure_to(), exposures),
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
    rig: facet("rig", m.project_col_rig(), values((r) => r.rigId, props.rigName)),
  }
  // The dialog is narrower than one toolbar row of every facet, so the facets take rows of their own.
  const rowsOfFacets = [main.slice(0, 3), main.slice(3, 7), main.slice(7), ...(more ? [EXPANDED_FACETS.map((id) => expanded[id])] : [])]
  const onFacets = (patch: PickerFilters) => setFilters((f) => ({ ...f, ...patch }))
  const searchControl = { label: m.project_col_session(), value: search, onChange: setSearch }
  const chips = useFacetChips({ search: searchControl, facets: { items: [...main, ...EXPANDED_FACETS.map((id) => expanded[id])], onChange: onFacets }, matchCount: shown.length })

  const evidence = (r: PickerRow): string => {
    if (r.footprint) return r.field?.kind === "equipment" ? m.project_add_fov_equipment() : m.project_add_fov_header()
    if (r.pointing) return r.field ? m.project_add_pointing_only() : m.ds_fov_unknown()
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
          <small className="text-muted-foreground">{r.blocked ?? m.domain_candidate_reason({ target: r.subjectName, rig: r.rigName })}</small>
        </>
      ),
    },
    { id: "start", header: m.project_add_col_start(), cell: (r) => (r.startAt ? formatDateTime(r.startAt) : "–"), sortValue: (r) => r.startAt },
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
    { id: "overlap", header: m.project_add_col_overlap(), cell: (r) => (r.overlap === null ? "–" : `${numberText(Math.round(r.overlap * 100))} %`), sortValue: (r) => r.overlap, align: "right" },
  ]
  const provenance = (r: PickerRow) => {
    const f = r.field
    const items = [
      ...(f?.kind === "equipment"
        ? [
            { label: m.project_add_image_size(), value: `${formatCount(f.widthPx)} × ${formatCount(f.heightPx)}`, source: m.project_add_fov_equipment() },
            { label: m.project_add_focal_length(), value: `${numberText(f.focalLengthMm)} mm`, source: m.project_add_fov_equipment() },
            { label: m.ds_pixel_scale(), value: `${numberText(Math.round(f.pixelScaleArcsec * 100) / 100)}″`, source: m.project_add_fov_equipment() },
            { label: m.domain_criterion_binning(), value: numberText(f.binning), source: m.project_add_fov_equipment() },
          ]
        : f?.kind === "header"
          ? [{ label: m.project_add_col_footprint(), value: `${formatDegrees(f.widthDeg, 2)} × ${formatDegrees(f.heightDeg, 2)}`, source: m.project_add_fov_header() }]
          : [{ label: m.project_add_col_footprint(), value: evidence(r) }]),
      { label: m.session_field_object(), value: r.object ?? m.palette_session_missing_object() },
      { label: m.session_field_gain(), value: r.gain === null ? "–" : numberText(r.gain) },
      { label: m.session_field_offset(), value: r.offset === null ? "–" : numberText(r.offset) },
      { label: m.domain_criterion_temperature(), value: r.temperatureC === null ? "–" : `${numberText(r.temperatureC)} °C` },
    ]
    return <KeyValueList items={items} columns={2} />
  }

  const follow = useFollowLink()
  // VSEL-FR-09: an input without a live copy offers reconnect (not when retired), locate a copy, or removing it explicitly.
  const rowActions = (r: PickerRow): MenuItem[] => {
    if (r.availability === "available") return []
    const locate: Action = { id: "locate", label: m.project_add_locate(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: r.sessionId } }) }
    const reconnect: Action = { id: "reconnect", label: m.project_add_reconnect(), run: () => follow({ to: "/settings/locations", search: r.locationIds[0] ? { locationId: r.locationIds[0] } : {} }) }
    const remove: Action = { id: "remove", label: m.project_remove(), run: () => setSelected(selected.filter((id) => id !== r.sessionId)) }
    return [...(r.availability === "retired" ? [] : [reconnect]), locate, ...(selected.includes(r.sessionId) ? [remove] : [])]
  }
  const selectMatchingAction: Action = { id: "select-matching", label: m.project_add_select_matching(), run: () => setSelected(selectMatching(selected, shown)) }
  const label = m.project_add_confirm({ count: selected.length, n: formatCount(selected.length) })
  const blocked = props.unavailable ?? (selected.length === 0 ? m.project_add_select_none() : stale > 0 ? m.project_blocker_superseded() : null)
  const confirm: Action = {
    id: "add-picked",
    label,
    kind: "primary",
    icon: Plus,
    unavailable: blocked ? { action: m.actions_blocked({ action: label }), reason: blocked, blockers: [] } : undefined,
    run: () => props.add(chosen.map((r) => r.suggestion)),
  }
  const centre = (() => {
    const first = suggestions[0]
    const at = first ? targetAt(first.subjectId) : null
    return at && at.raDeg !== null && at.decDeg !== null ? { ra: at.raDeg, dec: at.decDeg } : null
  })()

  return (
    <FormDialog open onOpenChange={(next) => !next && props.onClose()} title={m.project_add_sessions_title({ name: props.projectName })} size="lg" confirm={confirm}>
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
        empty={ordered.length === 0 ? m.project_add_none() : m.project_add_no_match()}
      />
      <PickerSummaryList summary={summary} outside={outside} rigName={props.rigName} />
    </FormDialog>
  )
}

function PickerSummaryList({ summary, outside, rigName }: { summary: ReturnType<typeof pickerSummary>; outside: number; rigName: (rigId: string) => string }) {
  const m = useMessages()
  const items = [
    { label: m.project_add_selection(), value: m.project_sessions_selected({ count: summary.sessions }) },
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
