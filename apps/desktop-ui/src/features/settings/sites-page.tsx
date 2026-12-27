/**
 * Settings › Observing sites (PLAN-FR-11, PLAN-FR-12, D-W170): the saved
 * sites with the default site, and Home's planning criteria.
 *
 * - Add site… and Edit… save a site at its revision (`planning_save_site`);
 *   Make default sets the default over the settings revision
 *   (`planning_set_default_site`). Either may move reminder subscriptions to
 *   reconfirmation; the library names them and Targets shows them.
 * - Remove asks first, then removes the site over both revisions
 *   (`planning_remove_site`). Removing the default makes the first remaining
 *   site by name the default (J15 journey, S5c), and the confirmation names
 *   it, or "No default site" when none remains. The name order is the
 *   library's, so the dialog takes the first remaining site of its list and
 *   sends it; a different successor at removal refuses and reads again.
 * - The site dialog shows no map until Show map, so opening it sends no tile
 *   request (installer privacy notice); place search runs on Search or Enter.
 * - The site dialog takes its coordinates from `SiteLocationField`: the
 *   fields are the record, and the map, place search and Use my location
 *   write into them; offline, "Map unavailable" replaces the map.
 * - Planning criteria: the values Home's Tonight and calendar use, the same
 *   ones setup's Index step asks for, with no defaults. Set criteria… saves
 *   them over the revision read (`planning_save_library_criteria`).
 *
 * A refusal keeps the dialog open with the user's values; a stale revision
 * reads the sites or criteria again first.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Plus, SlidersHorizontal } from "lucide-react"
import { useMemo, useRef, useState } from "react"
import { library, type ObservingSite, type PlanCriteriaValues, type PlanningSites, type SiteInput } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Column, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { ComboboxField, NumberField, TextField } from "@/components/app/fields"
import { fieldBlockers, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { SiteLocationField } from "@/components/app/pickers"
import { StatusBadge } from "@/components/app/status"
import { homeCriteriaQuery } from "@/components/domain/plan-criteria"
import { PlanCriteriaDialog } from "@/components/domain/plan-criteria-dialog"
import { SkyDarknessField, sqmOverrideError } from "@/components/domain/sky-darkness-field"
import { ListSection, SettingsPage } from "@/components/templates/settings-page"
import { numberText } from "@/lib/format"
import { suggestZone, zoneIds } from "@/lib/time-zone"
import type { Messages } from "@/lib/i18n"
import { Read } from "./parts"
import { settingsWrite, sitesQuery } from "./queries"
import { ReminderSettings } from "./reminder-settings"

function coordinates(m: Messages, site: ObservingSite): string {
  const { latitudeDeg: lat, longitudeDeg: lon } = site
  if (lat === null || lon === null) return "–"
  return m.site_coordinates({ latitude: numberText(Math.abs(lat)), ns: lat < 0 ? m.site_south() : m.site_north(), longitude: numberText(Math.abs(lon)), ew: lon < 0 ? m.site_west() : m.site_east() })
}

function siteColumns(m: Messages, defaultId: string | null): Column<ObservingSite>[] {
  return [
    {
      id: "name",
      header: m.site_name(),
      rowHeader: true,
      truncate: true,
      truncateMin: "name",
      sortValue: (s) => s.name,
      cell: (s) => s.name,
    },
    { id: "default", header: m.settings_default(), sortValue: (s) => (s.id === defaultId ? 0 : 1), cell: (s) => (s.id === defaultId ? <StatusBadge kind="site" value="default" /> : "") },
    { id: "coordinates", header: m.site_coordinates_header(), sortValue: (s) => s.latitudeDeg, cell: (s) => coordinates(m, s) },
    { id: "elevation", header: m.site_elevation(), align: "right", sortValue: (s) => s.elevationM, cell: (s) => (s.elevationM === null ? "–" : m.site_elevation_value({ metres: numberText(s.elevationM) })) },
    { id: "zone", header: m.site_time_zone(), sortValue: (s) => s.timeZone, cell: (s) => (s.timeZone || m.site_time_zone_unset()) },
  ]
}

/** The default after removing the default `site`: the first remaining site in the library's own order (by name), or none (J15 S5c, S5d). */
function nextDefault(data: PlanningSites, site: ObservingSite): ObservingSite | null {
  if (site.id !== data.defaultSiteId) return null
  return data.sites.find((s) => s.id !== site.id) ?? null
}

function removeSummary(m: Messages, data: PlanningSites, site: ObservingSite): string {
  const removed = m.project_remove_named({ name: site.name })
  if (site.id !== data.defaultSiteId) return removed
  const next = nextDefault(data, site)
  return m.settings_joined({ first: removed, second: next ? m.settings_default_named({ name: next.name }) : m.site_no_default() })
}

/** What Make default changes: the default, and the site the reminders move from (PLAN-FR-03: reminders follow the default site). */
function makeDefaultSummary(m: Messages, data: PlanningSites, site: ObservingSite): string {
  const named = m.settings_default_named({ name: site.name })
  const from = data.sites.find((s) => s.id === data.defaultSiteId)
  return from ? m.settings_joined({ first: named, second: m.site_reminders_change({ from: from.name, to: site.name }) }) : named
}

function criteriaItems(m: Messages, criteria: PlanCriteriaValues) {
  const darkness = { civil: m.criteria_darkness_civil(), nautical: m.criteria_darkness_nautical(), astronomical: m.criteria_darkness_astronomical() }[criteria.darkness]
  return [
    { label: m.criteria_min_altitude(), value: criteria.minAltitudeDeg === null ? "–" : m.site_degrees_value({ degrees: numberText(criteria.minAltitudeDeg) }) },
    { label: m.criteria_darkness(), value: darkness },
    { label: m.criteria_min_duration(), value: m.settings_value_minutes({ value: numberText(criteria.minDurationMinutes) }) },
  ]
}

export function SitesPage() {
  const m = useMessages()
  const client = useQueryClient()
  const sites = useQuery(sitesQuery())
  const criteria = useQuery(homeCriteriaQuery())
  // Only the id: the dialog reads the site from the current read, so a Save after `conflict` names the revision read again.
  const [editing, setEditing] = useState<string | null>(null)
  const editedSite = editing && editing !== "new" ? sites.data?.sites.find((s) => s.id === editing) : undefined
  const [settingCriteria, setSettingCriteria] = useState(false)
  const [settingLead, setSettingLead] = useState(false)
  const rowActions = (data: PlanningSites) => (site: ObservingSite): MenuItem[] => [
    {
      id: "make-default",
      label: m.settings_make_default(),
      unavailable: site.id === data.defaultSiteId ? { action: m.settings_make_default(), reason: m.status_default_site(), blockers: [] } : undefined,
      confirm: { title: m.site_make_default_title({ name: site.name }), summary: makeDefaultSummary(m, data, site), confirm: { label: m.settings_make_default() } },
      run: () => settingsWrite(client, () => library.planningSetDefaultSite(site.id, data.settingsRevision)),
    },
    { id: "edit-site", label: m.settings_edit(), opensDialog: true, run: () => setEditing(site.id) },
    { separator: true },
    {
      id: "remove-site",
      label: m.settings_remove(),
      kind: "destructive",
      confirm: { title: m.settings_remove_title({ name: site.name }), summary: removeSummary(m, data, site), confirm: { label: m.site_remove_confirm(), kind: "destructive" } },
      run: () => settingsWrite(client, () => library.planningRemoveSite(site.id, site.revision, data.settingsRevision, nextDefault(data, site)?.id ?? null)),
    },
  ]
  return (
    <SettingsPage title={m.settings_sites()}>
      <Read query={sites} label={m.site_list()}>
        {(data) => (
          <>
            <ListSection
              title={m.site_list()}
              add={{ id: "add-site", label: m.tonight_add_site(), icon: Plus, opensDialog: true, run: () => setEditing("new") }}
              table={{ label: m.site_list(), rows: data.sites, columns: siteColumns(m, data.defaultSiteId), getRowId: (s) => s.id, rowLabel: (s) => s.name, rowActions: rowActions(data), empty: m.site_none() }}
            />
            {data.sites.length > 0 && data.defaultSiteId === null ? <p>{m.site_no_default()}</p> : null}
          </>
        )}
      </Read>
      <Section
        title={m.home_criteria_title()}
        level={3}
        actions={criteria.data ? <ActionButton action={{ id: "set-criteria", label: m.home_set_criteria(), icon: SlidersHorizontal, opensDialog: true, run: () => setSettingCriteria(true) }} /> : undefined}
      >
        <Read query={criteria} label={m.home_criteria_title()}>
          {(record) => <KeyValueList items={criteriaItems(m, record.criteria)} />}
        </Read>
      </Section>
      <ReminderSettings editing={settingLead} onEditing={setSettingLead} />
      {editing === "new" || editedSite ? <SiteDialog site={editedSite ?? null} sites={sites.data?.sites ?? []} open onOpenChange={(open) => !open && setEditing(null)} /> : null}
      {criteria.data ? (
        <PlanCriteriaDialog
          record={criteria.data}
          open={settingCriteria}
          onOpenChange={setSettingCriteria}
          save={(next, expectedRevision) => settingsWrite(client, () => library.planningSaveLibraryCriteria(next, expectedRevision))}
        />
      ) : null}
    </SettingsPage>
  )
}

/** The zone ids grouped by region (the part before the slash), with `current` kept even when the webview's list lacks it. */
function zoneGroupsFor(current: string, other: string) {
  const ids = zoneIds()
  if (current && !ids.includes(current)) ids.push(current)
  const regions = new Map<string, string[]>()
  for (const id of ids) {
    const region = id.includes("/") ? id.slice(0, id.indexOf("/")) : other
    regions.set(region, [...(regions.get(region) ?? []), id])
  }
  return [...regions].map(([label, items]) => ({ label, items: items.map((value) => ({ value, label: value })) }))
}

interface SiteDraft {
  name: string
  latitudeDeg: number | null
  longitudeDeg: number | null
  elevationM: number | null
  obstructionFloorDeg: number | null
  timeZone: string
  bortleClass: number | null
  sqmOverride: number | null
}
const SITE_PATHS: FieldPaths<keyof SiteDraft> = {
  name: "name",
  latitudeDeg: "latitudeDeg",
  longitudeDeg: "longitudeDeg",
  elevationM: "elevationM",
  obstructionFloorDeg: "obstructionFloorDeg",
  timeZone: "timeZone",
  bortleClass: "bortleClass",
  sqmOverride: "sqmOverride",
}


export function SiteDialog({ site, sites, open, onOpenChange, onSaved }: { site: ObservingSite | null; sites: ObservingSite[]; open: boolean; onOpenChange: (open: boolean) => void; onSaved?: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<SiteDraft>(open, () => ({
    name: site?.name ?? "",
    latitudeDeg: site?.latitudeDeg ?? null,
    longitudeDeg: site?.longitudeDeg ?? null,
    elevationM: site?.elevationM ?? null,
    obstructionFloorDeg: site?.obstructionFloorDeg ?? null,
    timeZone: site?.timeZone ?? "",
    bortleClass: site?.bortleClass ?? null,
    sqmOverride: site?.sqmOverride ?? null,
  }))
  const suggested = useRef<string | null>(null)
  const zoneGroups = useMemo(() => zoneGroupsFor(values.timeZone, m.site_time_zone_group_other()), [values.timeZone, m])
  const label = site ? m.site_save_changes_button() : m.tonight_add_site()
  const within = (value: number | null, limit: number) => value !== null && Number.isFinite(value) && Math.abs(value) <= limit
  const errors = {
    name: !values.name.trim() ? m.site_error_name_empty() : sites.some((s) => s.id !== site?.id && s.name === values.name.trim()) ? m.site_error_name_taken({ name: values.name.trim() }) : undefined,
    latitudeDeg: within(values.latitudeDeg, 90) ? undefined : m.site_error_latitude(),
    longitudeDeg: within(values.longitudeDeg, 180) ? undefined : m.site_error_longitude(),
    elevationM: values.elevationM === null || Number.isFinite(values.elevationM) ? undefined : m.site_error_elevation(),
    obstructionFloorDeg: values.obstructionFloorDeg === null || (Number.isFinite(values.obstructionFloorDeg) && values.obstructionFloorDeg >= 0 && values.obstructionFloorDeg < 90) ? undefined : m.site_error_obstruction_floor(),
    timeZone: values.timeZone.trim() ? undefined : m.site_error_time_zone_empty(),
    sqmOverride: sqmOverrideError(m, values.sqmOverride),
  }
  // Built only once both coordinates are set: Save is unavailable until then (`errors`).
  const input: SiteInput | null =
    values.latitudeDeg !== null && values.longitudeDeg !== null
      ? { name: values.name.trim(), latitudeDeg: values.latitudeDeg, longitudeDeg: values.longitudeDeg, elevationM: values.elevationM, obstructionFloorDeg: values.obstructionFloorDeg, timeZone: values.timeZone.trim(), bortleClass: values.bortleClass, sqmOverride: values.sqmOverride }
      : null
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={site ? m.settings_edit_title({ name: site.name }) : m.tonight_add_site()}
      confirm={{
        id: "save-site",
        label,
        kind: "primary",
        run: () => (input === null ? undefined : refusing(settingsWrite(client, () => library.planningSaveSite(site?.id ?? null, site?.revision ?? null, input)).then((r) => (r.ok && onSaved?.(), r)), SITE_PATHS)),
      }}
    >
      <TextField label={m.site_name()} placeholder={m.site_name_placeholder()} value={values.name} onChange={(name) => set({ name })} field="name" error={shown(errors, "name")} autoFocus />
      <SiteLocationField
        value={{ latitude: values.latitudeDeg, longitude: values.longitudeDeg, elevation: values.elevationM }}
        onChange={(next) => {
          // A new site's empty zone is filled from the computer's zone when the site is near it; the user's own choice is never replaced.
          // A zone the app pre-filled is cleared again when the longitude leaves the band.
          const owned = !site && values.timeZone !== "" && values.timeZone === suggested.current
          const fill = !site && (values.timeZone === "" || owned) ? suggestZone(next.longitude) : null
          suggested.current = fill
          set({ latitudeDeg: next.latitude, longitudeDeg: next.longitude, elevationM: next.elevation, ...(fill ? { timeZone: fill } : owned ? { timeZone: "" } : {}) })
        }}
        errors={{ latitude: shown(errors, "latitudeDeg"), longitude: shown(errors, "longitudeDeg"), elevation: shown(errors, "elevationM") }}
      />
      <NumberField label={m.site_obstruction_floor_field()} value={values.obstructionFloorDeg} onChange={(obstructionFloorDeg) => set({ obstructionFloorDeg })} min={0} max={89} step={1} field="obstructionFloorDeg" error={shown(errors, "obstructionFloorDeg")} />
      <ComboboxField
        label={m.site_time_zone()}
        tip={m.site_time_zone_tip()}
        description={site && !site.timeZone ? m.site_time_zone_unset() : undefined}
        placeholder={m.site_time_zone_placeholder()}
        value={values.timeZone || null}
        onChange={(timeZone) => {
          suggested.current = null // the user's own choice is never cleared or replaced
          set({ timeZone: timeZone ?? "" })
        }}
        groups={zoneGroups}
        field="timeZone" error={shown(errors, "timeZone")}
        required
      />
      <SkyDarknessField
        bortleClass={values.bortleClass}
        sqmOverride={values.sqmOverride}
        onChange={set}
        latitude={values.latitudeDeg}
        longitude={values.longitudeDeg}
        sqmError={shown(errors, "sqmOverride")}
      />
    </FormDialog>
  )
}
