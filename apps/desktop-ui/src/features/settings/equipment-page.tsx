/**
 * Settings › Equipment (PLAN-EQ-FR-01..08): the saved rigs with their
 * filters and bands (`library_list_rig_filters`) and the cameras of those
 * rigs (`library_list_cameras`).
 *
 * - Add rig… and Edit… save a rig's camera and optics over its decision
 *   revision (`library_save_equipment`); a refusal keeps the dialog and the
 *   draft.
 * - Edit filters… replaces a rig's filter list over the list's revision
 *   (`rig_filters_save`; rig-filters-dialog.tsx), the same way.
 * - Add camera… and Edit… save a camera over its revision
 *   (`library_save_camera`); a refusal keeps the dialog and the draft.
 * - Each unknown FILTER value on a rig's confirmed sessions is a notice with
 *   Add filter and Not now (equipment-unknown-filters.tsx).
 * - Delete removes a rig or a camera nothing refers to. The library refuses
 *   one a session, Project or master still uses; the refusal shows beside
 *   the row's menu and nothing changes.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Plus } from "lucide-react"
import { useState } from "react"
import { type Camera, type ColorKind, type Equipment, type EquipmentInput, library, type Rig } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Column, MenuItem } from "@/components/app/contracts"
import { NumberField, SelectField, SwitchField, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { ListSection, SettingsPage } from "@/components/templates/settings-page"
import { formatList, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { DeletedElsewhere, Read } from "./parts"
import { UnknownFilters } from "./equipment-unknown-filters"
import { RigFiltersDialog } from "./rig-filters-dialog"
import { useHeldSave } from "./held-save"
import { camerasQuery, rigsQuery, settingsWrite } from "./queries"


type ColorChoice = ColorKind | "unknown"

function colorText(m: Messages, kind: ColorKind | null): string {
  return kind === "mono" ? m.equipment_mono() : kind === "osc" ? m.equipment_osc() : m.status_not_set()
}

const dash = (value: number | null) => (value === null ? "–" : numberText(value))

function rigColumns(m: Messages): Column<Rig>[] {
  return [
    { id: "name", header: m.equipment_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (r) => r.equipment.name, cell: (r) => r.equipment.name },
    { id: "camera", header: m.equipment_camera(), truncate: true, sortValue: (r) => r.equipment.camera, cell: (r) => r.equipment.camera ?? "–" },
    { id: "telescope", header: m.equipment_telescope(), truncate: true, sortValue: (r) => r.equipment.telescope, cell: (r) => r.equipment.telescope ?? "–" },
    { id: "focal", header: m.equipment_native_focal_length(), align: "right", sortValue: (r) => r.equipment.focalLengthMm, cell: (r) => dash(r.equipment.focalLengthMm) },
    { id: "kind", header: m.equipment_camera_kind(), sortValue: (r) => r.equipment.colorKind, cell: (r) => colorText(m, r.equipment.colorKind) },
    { id: "filters", header: m.equipment_filters(), truncate: true, sortValue: (r) => r.filters.filters.length, cell: (r) => (r.filters.filters.length > 0 ? formatList(r.filters.filters.map((f) => f.name)) : "–") },
    { id: "bands", header: m.equipment_bands(), sortValue: (r) => r.bands.length, cell: (r) => (r.bands.length > 0 ? formatList(r.bands) : "–") },
  ]
}

function cameraColumns(m: Messages): Column<Camera>[] {
  const yes = (on: boolean) => (on ? m.equipment_rotator_yes() : m.equipment_rotator_no())
  return [
    { id: "model", header: m.equipment_camera(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (c) => c.model, cell: (c) => c.model },
    { id: "alias", header: m.equipment_camera_alias(), truncate: true, sortValue: (c) => c.alias, cell: (c) => c.alias ?? "–" },
    { id: "darks", header: m.equipment_no_darks(), sortValue: (c) => (c.noDarks ? 1 : 0), cell: (c) => yes(c.noDarks) },
    { id: "bias", header: m.equipment_no_bias(), sortValue: (c) => (c.noBias ? 1 : 0), cell: (c) => yes(c.noBias) },
  ]
}

export function EquipmentPage() {
  const m = useMessages()
  const client = useQueryClient()
  const rigs = useQuery(rigsQuery())
  const cameras = useQuery(camerasQuery())
  // The record each dialog opened on. The dialog shows it as the page reads it now, and keeps it, with
  // its edits, once a read no longer lists it (deleted elsewhere), so a refresh never closes the dialog.
  const [editing, setEditing] = useState<Rig | "new" | null>(null)
  const [editingCamera, setEditingCamera] = useState<Camera | "new" | null>(null)
  const [filtersOf, setFiltersOf] = useState<Rig | null>(null)
  const rigNow = (opened: Rig) => rigs.data?.find((r) => r.equipment.id === opened.equipment.id)
  const cameraNow = (opened: Camera) => cameras.data?.find((camera) => camera.id === opened.id)
  const editedCamera = editingCamera && editingCamera !== "new" ? (cameraNow(editingCamera) ?? editingCamera) : undefined
  const cameraGone = editedCamera !== undefined && cameras.data !== undefined && cameraNow(editedCamera) === undefined
  const editedRig = editing && editing !== "new" ? (rigNow(editing) ?? editing) : undefined
  const rigGone = editedRig !== undefined && rigs.data !== undefined && rigNow(editedRig) === undefined
  const filtersRig = filtersOf ? (rigNow(filtersOf) ?? filtersOf) : undefined
  const filtersGone = filtersRig !== undefined && rigs.data !== undefined && rigNow(filtersRig) === undefined
  const rigActions = (rig: Rig): MenuItem[] => [
    { id: "edit-rig", label: m.settings_edit(), opensDialog: true, run: () => setEditing(rig) },
    { id: "edit-rig-filters", label: m.equipment_edit_filters(), opensDialog: true, run: () => setFiltersOf(rig) },
    { separator: true },
    {
      id: "delete-rig",
      label: m.settings_remove(),
      kind: "destructive",
      confirm: { title: m.settings_remove_title({ name: rig.equipment.name }), confirm: { label: m.settings_remove(), kind: "destructive" } },
      run: () => settingsWrite(client, () => library.libraryDeleteEquipment(rig.equipment.id, rig.equipment.decisionRevision)),
    },
  ]
  const cameraActions = (camera: Camera): MenuItem[] => [
    { id: "edit-camera", label: m.settings_edit(), opensDialog: true, run: () => setEditingCamera(camera) },
    { separator: true },
    {
      id: "delete-camera",
      label: m.settings_remove(),
      kind: "destructive",
      confirm: { title: m.settings_remove_title({ name: camera.alias ?? camera.model }), confirm: { label: m.settings_remove(), kind: "destructive" } },
      run: () => settingsWrite(client, () => library.libraryDeleteCamera(camera.id, camera.revision)),
    },
  ]
  return (
    <SettingsPage title={m.settings_equipment()}>
      <Read query={rigs} label={m.project_rigs()}>
        {(rows) => (
          <ListSection
            title={m.project_rigs()}
            add={{ id: "add-rig", label: m.settings_add_rig(), icon: Plus, opensDialog: true, run: () => setEditing("new") }}
            table={{ label: m.project_rigs(), rows, columns: rigColumns(m), getRowId: (r) => r.equipment.id, rowLabel: (r) => r.equipment.name, rowActions: rigActions, stickyFirstColumn: true, empty: m.equipment_no_rigs() }}
          />
        )}
      </Read>
      {rigs.data ? <UnknownFilters rigs={rigs.data} /> : null}
      <Read query={cameras} label={m.equipment_cameras()}>
        {(rows) => (
          <ListSection
            title={m.equipment_cameras()}
            table={{ label: m.equipment_cameras(), rows, columns: cameraColumns(m), getRowId: (c) => c.id, rowLabel: (c) => c.alias ?? c.model, rowActions: cameraActions, empty: m.equipment_no_cameras() }}
            add={{ id: "add-camera", label: m.equipment_add_camera(), icon: Plus, opensDialog: true, run: () => setEditingCamera("new") }}
          />
        )}
      </Read>
      {editingCamera === "new" || editedCamera ? <CameraDialog camera={editedCamera ?? null} gone={cameraGone} open onOpenChange={(open) => !open && setEditingCamera(null)} /> : null}
      {editing === "new" || editedRig ? <RigDialog rig={editedRig ?? null} gone={rigGone} open onOpenChange={(open) => !open && setEditing(null)} /> : null}
      {filtersRig ? <RigFiltersDialog rig={filtersRig} gone={filtersGone} open onOpenChange={(open) => !open && setFiltersOf(null)} /> : null}
    </SettingsPage>
  )
}

interface RigDraft {
  /** A new rig's id, chosen when the dialog opens and sent with every Save, so a retry of a save that committed but whose reply was lost never adds a second rig; null for an edit. */
  createId: string | null
  name: string
  camera: string
  telescope: string
  focalLengthMm: number | null
  pixelSizeUm: number | null
  sensorWidthPx: number | null
  sensorHeightPx: number | null
  colorKind: ColorChoice
}
const RIG_PATHS: FieldPaths<keyof RigDraft> = {
  name: "name",
  focalLengthMm: "focalLengthMm",
  pixelSizeUm: "pixelSizeUm",
  sensorWidthPx: "sensorWidthPx",
  sensorHeightPx: "sensorHeightPx",
}


function draftOf(rig: Rig | null): RigDraft {
  const e = rig?.equipment
  return {
    createId: rig ? null : crypto.randomUUID(),
    name: e?.name ?? "",
    camera: e?.camera ?? "",
    telescope: e?.telescope ?? "",
    focalLengthMm: e?.focalLengthMm ?? null,
    pixelSizeUm: e?.pixelSizeUm ?? null,
    sensorWidthPx: e?.sensorWidthPx ?? null,
    sensorHeightPx: e?.sensorHeightPx ?? null,
    colorKind: e?.colorKind ?? "unknown",
  }
}

function inputOf(id: string | null, draft: RigDraft): EquipmentInput {
  const text = (value: string) => value.trim() || null
  return {
    id,
    name: draft.name.trim(),
    camera: text(draft.camera),
    telescope: text(draft.telescope),
    focalLengthMm: draft.focalLengthMm,
    pixelSizeUm: draft.pixelSizeUm,
    sensorWidthPx: draft.sensorWidthPx,
    sensorHeightPx: draft.sensorHeightPx,
    colorKind: draft.colorKind === "unknown" ? null : draft.colorKind,
  }
}

/** The record a dialog saves over: its id (a new record's chosen id) and its revision (null to create). */
interface RecordAt {
  id: string | null
  revision: number | null
}

const RIG_FIELDS = ["name", "camera", "telescope", "focalLengthMm", "pixelSizeUm", "sensorWidthPx", "sensorHeightPx", "colorKind"] as const satisfies readonly (keyof RigDraft)[]
const CAMERA_FIELDS = ["model", "alias", "noDarks", "noBias"] as const satisfies readonly (keyof CameraDraft)[]

/** Equal as the library saves them: text trimmed. */
function sameValue<D>(field: keyof D, a: D, b: D): boolean {
  const x = a[field]
  const y = b[field]
  return typeof x === "string" && typeof y === "string" ? x.trim() === y.trim() : x === y
}

const positive = (value: number | null) => value === null || (Number.isFinite(value) && value > 0)
const wholePositive = (value: number | null) => value === null || (Number.isInteger(value) && value > 0)

/** Add rig… or Edit…: the rig's name, camera and optics; every measurement is optional and positive. */
function RigDialog({ rig, gone, open, onOpenChange }: { rig: Rig | null; gone: boolean; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<RigDraft>(open, () => draftOf(rig))
  const save = useHeldSave<RigDraft, RecordAt, Equipment>(() => ({ draft: values, at: { id: rig?.equipment.id ?? values.createId, revision: rig ? rig.equipment.decisionRevision : null } }))
  const label = m.settings_save()
  const errors = {
    name: values.name.trim() ? undefined : m.settings_name_required(),
    focalLengthMm: positive(values.focalLengthMm) ? undefined : m.equipment_error_mm(),
    pixelSizeUm: positive(values.pixelSizeUm) ? undefined : m.equipment_error_microns(),
    sensorWidthPx: wholePositive(values.sensorWidthPx) ? undefined : m.equipment_error_whole_pixels(),
    sensorHeightPx: wholePositive(values.sensorHeightPx) ? undefined : m.equipment_error_whole_pixels(),
  }
  const kinds: { value: ColorChoice; label: string }[] = [
    { value: "unknown", label: m.status_not_set() },
    { value: "mono", label: m.equipment_mono() },
    { value: "osc", label: m.equipment_osc_colour() },
  ]
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={rig ? m.settings_edit_title({ name: rig.equipment.name }) : m.settings_add_rig()}
      confirm={{
        id: "save-rig",
        label,
        kind: "primary",
        unavailable: blockedByErrors(m, label, errors),
        run: () =>
          refusing(
            settingsWrite(client, () =>
              save(values, {
                command: "librarySaveEquipment",
                fields: RIG_FIELDS,
                same: sameValue,
                send: (draft, at) => {
                  const input = inputOf(at.id, draft)
                  return (id) => library.librarySaveEquipment(input, at.revision, id)
                },
                read: async (at, reply) => {
                  const id = reply?.id ?? at.id
                  const read = await library.libraryListRigFilters()
                  if (!read.ok) return read
                  const saved = read.data.find((r) => r.equipment.id === id)
                  return { ok: true, data: saved ? { draft: { ...draftOf(saved), createId: null }, at: { id: saved.equipment.id, revision: saved.equipment.decisionRevision } } : null }
                },
                set,
              }),
            ),
            RIG_PATHS,
          ),
      }}
    >
      {gone && rig ? <DeletedElsewhere name={rig.equipment.name} /> : null}
      <TextField label={m.equipment_rig_name()} value={values.name} onChange={(name) => set({ name })} error={shown(errors, "name")} autoFocus />
      <TextField label={m.equipment_camera()} value={values.camera} onChange={(camera) => set({ camera })} />
      <SelectField<ColorChoice> label={m.equipment_camera_kind()} value={values.colorKind} options={kinds} onChange={(colorKind) => set({ colorKind })} />
      <TextField label={m.equipment_telescope()} value={values.telescope} onChange={(telescope) => set({ telescope })} />
      <NumberField label={m.equipment_native_focal_length()} min={1} step={1} value={values.focalLengthMm} onChange={(focalLengthMm) => set({ focalLengthMm })} error={shown(errors, "focalLengthMm")} />
      <NumberField label={m.equipment_pixel_size()} min={0.1} step={0.01} value={values.pixelSizeUm} onChange={(pixelSizeUm) => set({ pixelSizeUm })} error={shown(errors, "pixelSizeUm")} />
      <NumberField label={m.equipment_sensor_width()} min={1} step={1} value={values.sensorWidthPx} onChange={(sensorWidthPx) => set({ sensorWidthPx })} error={shown(errors, "sensorWidthPx")} />
      <NumberField label={m.equipment_sensor_height()} min={1} step={1} value={values.sensorHeightPx} onChange={(sensorHeightPx) => set({ sensorHeightPx })} error={shown(errors, "sensorHeightPx")} />
    </FormDialog>
  )
}

interface CameraDraft {
  /** A new camera's id, chosen when the dialog opens and sent with every Save, as for a rig; null for an edit. */
  createId: string | null
  model: string
  alias: string
  noDarks: boolean
  noBias: boolean
}
const CAMERA_PATHS: FieldPaths<keyof CameraDraft> = { model: "model", alias: "alias" }

function cameraDraftOf(camera: Camera | null): CameraDraft {
  return {
    createId: camera ? null : crypto.randomUUID(),
    model: camera?.model ?? "",
    alias: camera?.alias ?? "",
    noDarks: camera?.noDarks ?? false,
    noBias: camera?.noBias ?? false,
  }
}

function CameraDialog({ camera, gone, open, onOpenChange }: { camera: Camera | null; gone: boolean; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<CameraDraft>(open, () => cameraDraftOf(camera))
  const label = m.settings_save()
  const errors = { model: values.model.trim() ? undefined : m.settings_name_required() }
  const held = useHeldSave<CameraDraft, RecordAt, Camera>(() => ({ draft: values, at: { id: camera?.id ?? values.createId, revision: camera?.revision ?? null } }))
  const save = () =>
    settingsWrite(client, () =>
      held(values, {
        command: "librarySaveCamera",
        fields: CAMERA_FIELDS,
        same: sameValue,
        send: (draft, at) => {
          const input = { id: at.id, model: draft.model.trim(), alias: draft.alias.trim() || null, noDarks: draft.noDarks, noBias: draft.noBias }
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
      open={open}
      onOpenChange={onOpenChange}
      title={camera ? m.settings_edit_title({ name: camera.alias ?? camera.model }) : m.equipment_add_camera()}
      confirm={{ id: "save-camera", label, kind: "primary", unavailable: blockedByErrors(m, label, errors), run: () => refusing(save(), CAMERA_PATHS) }}
    >
      {gone && camera ? <DeletedElsewhere name={camera.alias ?? camera.model} /> : null}
      <TextField label={m.equipment_camera()} value={values.model} onChange={(model) => set({ model })} error={shown(errors, "model")} autoFocus />
      <TextField label={m.equipment_camera_alias()} value={values.alias} onChange={(alias) => set({ alias })} error={shown(errors, "alias")} />
      <SwitchField label={m.equipment_no_darks()} checked={values.noDarks} onChange={(noDarks) => set({ noDarks })} />
      <SwitchField label={m.equipment_no_bias()} checked={values.noBias} onChange={(noBias) => set({ noBias })} />
    </FormDialog>
  )
}
