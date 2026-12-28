/**
 * Settings › Equipment (PLAN-EQ-FR-01..08): a section each for rigs,
 * cameras, telescopes, reducers and filters, each read on its own, so one
 * failed read leaves the others (J15 S1). The header's Add equipment menu
 * adds any of them; an empty section keeps its own Add… in its empty state.
 *
 * - A rig picks its camera, telescope and reducer from their records
 *   (rig-dialog.tsx) and shows the field of view the library returns, or
 *   Unknown (PLAN-EQ-FR-05), and its dated versions (rig-history.tsx).
 * - Edit filters… picks the rig's filters from the filter records
 *   (`rig_filters_save` selecting each record by id; rig-filter-picker.tsx); a
 *   filter's own fields are edited only on the filter (PLAN-EQ-FR-01).
 * - Add camera… and Edit… save a camera over its revision
 *   (`library_save_camera`); telescopes, reducers and filter records the
 *   the rigs that use it, each linked to its row (`?rigId=`).
 * - Each unknown FILTER value on a rig's confirmed sessions is a notice with
 *   Add filter and Not now (equipment-unknown-filters.tsx).
 * - Delete removes a record nothing refers to. The library refuses one a
 *   session, rig version, Project or master still uses; the refusal shows
 *   beside the row's menu and nothing changes.
 */
import { type UseQueryResult, useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useSearch } from "@tanstack/react-router"
import { Plus } from "lucide-react"
import { useEffect, useState } from "react"
import { type Camera, type ColorKind, type FilterRecord, library, type Reducer, type Rig, type RigVersion_Serialize, type Telescope } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionMenu } from "@/components/app/actions"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { NumberField, SelectField, SwitchField, TextField } from "@/components/app/fields"
import { fieldBlockers, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { SettingsPage } from "@/components/templates/settings-page"
import { formatDegrees, formatList, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { filterRecordsQuery, reducersQuery, rigVersionsQuery, telescopesQuery } from "./equipment-queries"
import { deleteItem, FilterDialog, filterColumns, RecordSection, type RecordAt, ReducerDialog, reducerColumns, sameValue, TelescopeDialog, telescopeColumns, UsedBy } from "./equipment-sections"
import { UnknownFilters } from "./equipment-unknown-filters"
import { UnlinkedRigs } from "./equipment-unlinked-rigs"
import { BuiltInFilters, UnmappedFilterValues } from "./filter-config"
import { useHeldSave } from "./held-save"
import { readFailureText } from "@/components/app/run-result"
import { DeletedElsewhere } from "./parts"
import { camerasQuery, rigsQuery, settingsWrite } from "./queries"
import { RigDialog } from "./rig-dialog"
import { RigFilterPicker } from "./rig-filter-picker"
import { type Components, currentVersion, usedBy, VersionsCell } from "./rig-history"

function colorText(m: Messages, kind: ColorKind | null): string {
  return kind === "mono" ? m.equipment_mono() : kind === "osc" ? m.equipment_osc() : m.status_not_set()
}


/** The field of view the library returns for the rig; Unknown while any value it needs is unknown. */
function fovText(m: Messages, rig: Rig): string {
  const fov = rig.fieldOfView
  if (!fov || fov.widthDeg === null || fov.heightDeg === null) return m.status_unknown()
  return m.equipment_fov_value({ width: formatDegrees(fov.widthDeg), height: formatDegrees(fov.heightDeg) })
}

const cameraName = (camera: Camera) => camera.alias ?? camera.model

type VersionReads = ReadonlyMap<string, UseQueryResult<RigVersion_Serialize[]>>

function rigColumns(m: Messages, versions: VersionReads, components: Components): Column<Rig>[] {
  return [
    {
      id: "name",
      header: m.equipment_name(),
      rowHeader: true,
      truncate: true,
      truncateMin: "name",
      sortValue: (r) => r.equipment.name,
      cell: (r) => r.equipment.name,
    },
    { id: "camera", header: m.equipment_camera(), truncate: true, sortValue: (r) => r.equipment.camera, cell: (r) => r.equipment.camera ?? "–" },
    { id: "telescope", header: m.equipment_telescope(), truncate: true, sortValue: (r) => r.equipment.telescope, cell: (r) => r.equipment.telescope ?? "–" },
    { id: "focal", header: m.equipment_native_focal_length(), align: "right", hideable: true, defaultHidden: true, sortValue: (r) => r.equipment.focalLengthMm, cell: (r) => (r.equipment.focalLengthMm === null ? "–" : numberText(r.equipment.focalLengthMm)) },
    { id: "kind", header: m.equipment_camera_kind(), hideable: true, defaultHidden: true, sortValue: (r) => r.equipment.colorKind, cell: (r) => colorText(m, r.equipment.colorKind) },
    { id: "fov", header: m.equipment_field_of_view(), sortValue: (r) => r.fieldOfView?.widthDeg ?? null, cell: (r) => fovText(m, r) },
    { id: "filters", header: m.equipment_filters(), truncate: true, sortValue: (r) => r.filters.filters.length, cell: (r) => (r.filters.filters.length > 0 ? formatList(r.filters.filters.map((f) => f.name)) : "–") },
    { id: "bands", header: m.equipment_bands(), hideable: true, defaultHidden: true, sortValue: (r) => r.bands.length, cell: (r) => (r.bands.length > 0 ? formatList(r.bands) : "–") },
    {
      id: "version",
      header: m.equipment_version_since(),
      sortValue: (r) => currentVersion(versions.get(r.equipment.id)?.data)?.validFrom ?? null,
      cell: (r) => <VersionsCell rig={r} versions={versions.get(r.equipment.id)} components={components} />,
    },
  ]
}

function cameraColumns(m: Messages, users: ReadonlyMap<string, Rig[]>): Column<Camera>[] {
  const yes = (on: boolean) => (on ? m.equipment_rotator_yes() : m.equipment_rotator_no())
  return [
    { id: "model", header: m.equipment_camera(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (c) => c.model, cell: (c) => c.model },
    { id: "alias", header: m.equipment_camera_alias(), truncate: true, sortValue: (c) => c.alias, cell: (c) => c.alias ?? "–" },
    { id: "darks", header: m.equipment_no_darks(), sortValue: (c) => (c.noDarks ? 1 : 0), cell: (c) => yes(c.noDarks) },
    { id: "bias", header: m.equipment_no_bias(), sortValue: (c) => (c.noBias ? 1 : 0), cell: (c) => yes(c.noBias) },
    { id: "used", header: m.calibration_used_by(), sortValue: (c) => users.get(c.id)?.length ?? 0, cell: (c) => <UsedBy rigs={users.get(c.id)} /> },
  ]
}

type Editing<T> = T | "new" | null

/** The record a dialog opened on, as the page reads it now; kept, with its edits, once a read no longer lists it (deleted elsewhere), so a refresh never closes the dialog. */
function opened<T>(editing: Editing<T>, rows: readonly T[] | undefined, same: (a: T, b: T) => boolean): { record: T | null; gone: boolean; open: boolean } {
  if (editing === null) return { record: null, gone: false, open: false }
  if (editing === "new") return { record: null, gone: false, open: true }
  const now = rows?.find((row) => same(row, editing))
  return { record: now ?? editing, gone: rows !== undefined && now === undefined, open: true }
}

const byRig = (a: Rig, b: Rig) => a.equipment.id === b.equipment.id
const byId = (a: { id: string }, b: { id: string }) => a.id === b.id

/**
 * Why Edit… waits on a rig: its camera, telescope and reducer pick lists and
 * its versions must be read, or the dialog would start from a partial draft
 * and a save could drop a component's name or record the wrong optics.
 * Undefined once every read has data.
 */
function notReady(m: Messages, label: string, reads: readonly (UseQueryResult<unknown> | undefined)[]): Action["unavailable"] {
  const failed = reads.find((read) => read?.isError)
  if (failed) return { action: m.actions_blocked({ action: label }), reason: readFailureText(m, failed.error), blockers: [] }
  if (reads.some((read) => read?.data === undefined)) return { action: m.actions_blocked({ action: label }), reason: m.common_loading(), blockers: [] }
  return undefined
}

export function EquipmentPage() {
  const m = useMessages()
  const client = useQueryClient()
  const search = useSearch({ strict: false }) as Record<string, string | undefined>
  const rigs = useQuery(rigsQuery())
  const cameras = useQuery(camerasQuery())
  const telescopes = useQuery(telescopesQuery())
  const reducers = useQuery(reducersQuery())
  const filters = useQuery(filterRecordsQuery())
  const rigIds = rigs.data?.map((r) => r.equipment.id) ?? []
  const versionReads = useQueries({ queries: rigIds.map((id) => rigVersionsQuery(id)) })
  const versions: VersionReads = new Map(rigIds.flatMap((id, i) => (versionReads[i] ? [[id, versionReads[i]] as const] : [])))
  const versionLists = new Map(rigIds.flatMap((id, i) => (versionReads[i]?.data ? [[id, versionReads[i].data] as const] : [])))
  const users = usedBy(rigs.data ?? [], versionLists)
  const components: Components = { cameras: cameras.data ?? [], telescopes: telescopes.data ?? [], reducers: reducers.data ?? [] }
  const [editing, setEditing] = useState<Editing<Rig>>(null)
  const [editingCamera, setEditingCamera] = useState<Editing<Camera>>(null)
  const [editingTelescope, setEditingTelescope] = useState<Editing<Telescope>>(null)
  const [editingReducer, setEditingReducer] = useState<Editing<Reducer>>(null)
  const [editingFilter, setEditingFilter] = useState<Editing<FilterRecord>>(null)
  const [filtersOf, setFiltersOf] = useState<Rig | null>(null)
  const rig = opened(editing, rigs.data, byRig)
  const camera = opened(editingCamera, cameras.data, byId)
  const telescope = opened(editingTelescope, telescopes.data, byId)
  const reducer = opened(editingReducer, reducers.data, byId)
  const filter = opened(editingFilter, filters.data, byId)
  const filtersRig = opened(filtersOf, rigs.data, byRig)
  // A Used by link names one rig: its row is marked current and takes focus once it is listed; an unknown id opens none.
  const openRigId = search.rigId && rigs.data?.some((r) => r.equipment.id === search.rigId) ? search.rigId : null
  useEffect(() => {
    if (!openRigId) return
    document.querySelector<HTMLElement>('#main tr[aria-current="true"] [data-row-actions]')?.focus()
  }, [openRigId])
  const add = {
    rig: { id: "add-rig", label: m.settings_add_rig(), icon: Plus, opensDialog: true, run: () => setEditing("new") },
    camera: { id: "add-camera", label: m.equipment_add_camera(), icon: Plus, opensDialog: true, run: () => setEditingCamera("new") },
    telescope: { id: "add-telescope", label: m.equipment_add_telescope(), icon: Plus, opensDialog: true, run: () => setEditingTelescope("new") },
    reducer: { id: "add-reducer", label: m.equipment_add_reducer(), icon: Plus, opensDialog: true, run: () => setEditingReducer("new") },
    filter: { id: "add-filter-record", label: m.equipment_add_filter(), icon: Plus, opensDialog: true, run: () => setEditingFilter("new") },
  } satisfies Record<string, Action>
  const menu: MenuItem[] = [
    { ...add.camera, label: m.equipment_camera() },
    { ...add.telescope, label: m.equipment_telescope() },
    { ...add.reducer, label: m.equipment_reducer() },
    { ...add.filter, label: m.equipment_filter() },
    { ...add.rig, label: m.equipment_rig() },
  ]
  const write = (run: () => ReturnType<typeof library.libraryDeleteCamera>) => () => settingsWrite(client, run)
  const rigActions = (r: Rig): MenuItem[] => {
    const editLabel = m.settings_edit()
    const filtersLabel = m.equipment_edit_filters()
    return [
      { id: "edit-rig", label: editLabel, opensDialog: true, unavailable: notReady(m, editLabel, [cameras, telescopes, reducers, versions.get(r.equipment.id)]), run: () => setEditing(r) },
      { id: "edit-rig-filters", label: filtersLabel, opensDialog: true, unavailable: notReady(m, filtersLabel, [filters]), run: () => setFiltersOf(r) },
      ...deleteItem(m, r.equipment.name, write(() => library.libraryDeleteEquipment(r.equipment.id, r.equipment.decisionRevision))),
    ]
  }
  const cameraActions = (c: Camera): MenuItem[] => [
    { id: "edit-camera", label: m.settings_edit(), opensDialog: true, run: () => setEditingCamera(c) },
    ...deleteItem(m, cameraName(c), write(() => library.libraryDeleteCamera(c.id, c.revision))),
  ]
  const telescopeActions = (t: Telescope): MenuItem[] => [
    { id: "edit-telescope", label: m.settings_edit(), opensDialog: true, run: () => setEditingTelescope(t) },
    ...deleteItem(m, t.name, write(() => library.libraryDeleteTelescope(t.id, t.revision))),
  ]
  const reducerActions = (r: Reducer): MenuItem[] => [
    { id: "edit-reducer", label: m.settings_edit(), opensDialog: true, run: () => setEditingReducer(r) },
    ...deleteItem(m, r.name, write(() => library.libraryDeleteReducer(r.id, r.revision))),
  ]
  const filterActions = (f: FilterRecord): MenuItem[] => [
    { id: "edit-filter-record", label: m.settings_edit(), opensDialog: true, run: () => setEditingFilter(f) },
    ...deleteItem(m, f.name, write(() => library.libraryDeleteFilter(f.id, f.revision))),
  ]
  const close = (clear: (value: null) => void) => (open: boolean) => {
    if (!open) clear(null)
  }
  return (
    <SettingsPage title={m.settings_equipment()} actions={<ActionMenu label={m.equipment_add_menu()} items={menu} />}>
      <RecordSection query={rigs} title={m.project_rigs()} add={add.rig} empty={m.equipment_no_rigs()} columns={rigColumns(m, versions, components)} getRowId={(r) => r.equipment.id} rowLabel={(r) => r.equipment.name} rowActions={rigActions} activeRowId={openRigId} />
      {rigs.data ? <UnlinkedRigs rigs={rigs.data} onPick={setEditing} /> : null}
      {rigs.data ? <UnknownFilters rigs={rigs.data} /> : null}
      <RecordSection query={cameras} title={m.equipment_cameras()} add={add.camera} empty={m.equipment_no_cameras()} columns={cameraColumns(m, users)} getRowId={(c) => c.id} rowLabel={cameraName} rowActions={cameraActions} />
      <RecordSection query={telescopes} title={m.equipment_telescopes()} add={add.telescope} empty={m.equipment_no_telescopes()} columns={telescopeColumns(m, users)} getRowId={(t) => t.id} rowLabel={(t) => t.name} rowActions={telescopeActions} />
      <RecordSection query={reducers} title={m.equipment_reducers()} add={add.reducer} empty={m.equipment_no_reducers()} columns={reducerColumns(m, users)} getRowId={(r) => r.id} rowLabel={(r) => r.name} rowActions={reducerActions} />
      <RecordSection query={filters} title={m.equipment_filters()} add={add.filter} empty={m.tonight_no_filters()} columns={filterColumns(m, users)} getRowId={(f) => f.id} rowLabel={(f) => f.name} rowActions={filterActions} />
      <BuiltInFilters />
      <UnmappedFilterValues />
      {camera.open ? <CameraDialog camera={camera.record} gone={camera.gone} open onOpenChange={close(setEditingCamera)} /> : null}
      {telescope.open ? <TelescopeDialog record={telescope.record} gone={telescope.gone} open onOpenChange={close(setEditingTelescope)} /> : null}
      {reducer.open ? <ReducerDialog record={reducer.record} gone={reducer.gone} open onOpenChange={close(setEditingReducer)} /> : null}
      {filter.open ? <FilterDialog record={filter.record} gone={filter.gone} open onOpenChange={close(setEditingFilter)} /> : null}
      {rig.open ? <RigDialog rig={rig.record} gone={rig.gone} open onOpenChange={close(setEditing)} components={components} versions={rig.record ? versions.get(rig.record.equipment.id)?.data : []} /> : null}
      {filtersRig.record && filters.data ? <RigFilterPicker rig={filtersRig.record} gone={filtersRig.gone} open onOpenChange={close(setFiltersOf)} records={filters.data} /> : null}
    </SettingsPage>
  )
}

const CAMERA_FIELDS = ["model", "alias", "noDarks", "noBias", "colorKind", "pixelSizeUm", "sensorWidthPx", "sensorHeightPx"] as const satisfies readonly (keyof CameraDraft)[]

interface CameraDraft {
  /** A new camera's id, chosen when the dialog opens and sent with every Save, as for a rig; null for an edit. */
  createId: string | null
  model: string
  alias: string
  noDarks: boolean
  noBias: boolean
  colorKind: ColorKind | "unknown"
  pixelSizeUm: number | null
  sensorWidthPx: number | null
  sensorHeightPx: number | null
}
const CAMERA_PATHS: FieldPaths<keyof CameraDraft> = { model: "model", alias: "alias", pixelSizeUm: "pixelSizeUm", sensorWidthPx: "sensorWidthPx", sensorHeightPx: "sensorHeightPx" }
const positive = (value: number | null) => value === null || (Number.isFinite(value) && value > 0)
const wholePositive = (value: number | null) => value === null || (Number.isInteger(value) && value > 0)

function cameraDraftOf(camera: Camera | null): CameraDraft {
  return {
    createId: camera ? null : crypto.randomUUID(),
    model: camera?.model ?? "",
    alias: camera?.alias ?? "",
    noDarks: camera?.noDarks ?? false,
    noBias: camera?.noBias ?? false,
    colorKind: camera?.colorKind ?? "unknown",
    pixelSizeUm: camera?.pixelSizeUm ?? null,
    sensorWidthPx: camera?.sensorWidthPx ?? null,
    sensorHeightPx: camera?.sensorHeightPx ?? null,
  }
}

export function CameraDialog({ camera, gone, open, onOpenChange, onSaved }: { camera: Camera | null; gone: boolean; open: boolean; onOpenChange: (open: boolean) => void; onSaved?: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<CameraDraft>(open, () => cameraDraftOf(camera))
  const label = m.settings_save()
  const errors = {
    model: values.model.trim() ? undefined : m.settings_name_required(),
    pixelSizeUm: positive(values.pixelSizeUm) ? undefined : m.equipment_error_microns(),
    sensorWidthPx: wholePositive(values.sensorWidthPx) ? undefined : m.equipment_error_whole_pixels(),
    sensorHeightPx: wholePositive(values.sensorHeightPx) ? undefined : m.equipment_error_whole_pixels(),
  }
  const kinds: { value: CameraDraft["colorKind"]; label: string }[] = [
    { value: "unknown", label: m.status_not_set() },
    { value: "mono", label: m.equipment_mono() },
    { value: "osc", label: m.equipment_osc_colour() },
  ]
  const held = useHeldSave<CameraDraft, RecordAt, Camera>(() => ({ draft: values, at: { id: camera?.id ?? values.createId, revision: camera?.revision ?? null } }))
  const save = () =>
    settingsWrite(client, () =>
      held(values, {
        command: "librarySaveCamera",
        fields: CAMERA_FIELDS,
        same: sameValue,
        send: (draft, at) => {
          const input = { id: at.id, model: draft.model.trim(), alias: draft.alias.trim() || null, noDarks: draft.noDarks, noBias: draft.noBias, colorKind: draft.colorKind === "unknown" ? null : draft.colorKind, pixelSizeUm: draft.pixelSizeUm, sensorWidthPx: draft.sensorWidthPx, sensorHeightPx: draft.sensorHeightPx }
          return (id) => library.librarySaveCamera(input, at.revision, id)
        },
        read: async (at, reply) => {
          const id = reply?.id ?? at.id
          const read = await library.libraryListCameras()
          if (!read.ok) return read
          const saved = read.data.find((c) => c.id === id)
          return { ok: true, data: saved ? { draft: { ...cameraDraftOf(saved), createId: null }, at: { id: saved.id, revision: saved.revision } } : null }
        },
        set,
      }),
    )

  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={camera ? m.settings_edit_title({ name: camera.alias ?? camera.model }) : m.equipment_add_camera()}
      confirm={{ id: "save-camera", label, kind: "primary", run: () => refusing(save().then((r) => (r.ok && onSaved?.(), r)), CAMERA_PATHS) }}
    >
      {gone && camera ? <DeletedElsewhere name={camera.alias ?? camera.model} /> : null}
      <TextField label={m.equipment_camera()} value={values.model} onChange={(model) => set({ model })} field="model" error={shown(errors, "model")} autoFocus />
      <TextField label={m.equipment_camera_alias()} value={values.alias} onChange={(alias) => set({ alias })} field="alias" error={shown(errors, "alias")} />
      <SelectField<CameraDraft["colorKind"]> label={m.equipment_camera_kind()} value={values.colorKind} options={kinds} onChange={(colorKind) => set({ colorKind })} />
      <NumberField label={m.equipment_pixel_size()} min={0.1} step={0.01} value={values.pixelSizeUm} onChange={(pixelSizeUm) => set({ pixelSizeUm })} field="pixelSizeUm" error={shown(errors, "pixelSizeUm")} />
      <NumberField label={m.equipment_sensor_width()} min={1} step={1} value={values.sensorWidthPx} onChange={(sensorWidthPx) => set({ sensorWidthPx })} field="sensorWidthPx" error={shown(errors, "sensorWidthPx")} />
      <NumberField label={m.equipment_sensor_height()} min={1} step={1} value={values.sensorHeightPx} onChange={(sensorHeightPx) => set({ sensorHeightPx })} field="sensorHeightPx" error={shown(errors, "sensorHeightPx")} />
      <SwitchField label={m.equipment_no_darks()} checked={values.noDarks} onChange={(noDarks) => set({ noDarks })} />
      <SwitchField label={m.equipment_no_bias()} checked={values.noBias} onChange={(noBias) => set({ noBias })} />
    </FormDialog>
  )
}
