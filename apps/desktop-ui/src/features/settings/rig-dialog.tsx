/**
 * Add rig… and Edit… (PLAN-EQ-FR-01, PLAN-EQ-FR-05..07): a rig's name, its
 * camera, telescope and reducer picked from their records, and its optics.
 * The camera's sensor size and Mono or OSC are still entered here: the
 * library keeps no geometry on a camera record yet.
 *
 * Save writes the rig over its decision revision (`library_save_equipment`,
 * held as sent: held-save.ts). When the picked camera, telescope, reducer or
 * focal length differ from the rig's current version, the dialog asks from
 * when (today by default) and Save then adds that dated version
 * (`library_add_rig_version`), with one id held until it is saved, so a
 * retry never adds a second one. A rename adds no version. A start date the
 * rig already has a version from is refused here, before anything is
 * written, so that refusal never leaves the rig changed. A refusal of
 * either write keeps the dialog and the draft; once the rig is saved, Save
 * sends only the version, unless the draft changed since, when it saves the
 * rig again first.
 *
 * A new rig needs a focal length (J15 S3); a saved rig read without one
 * keeps it blank, as Unknown.
 *
 * `RigFilterPicker` is the rig's Edit filters…: it picks which filter
 * records the rig selects (`rig_filters_save`, each by id, so a record keeps
 * its saved fields). A filter's own fields are edited only on the filter
 * (PLAN-EQ-FR-01).
 */
import { useQueryClient } from "@tanstack/react-query"
import { useRef } from "react"
import { type ActionResult, type ColorKind, type Equipment, type EquipmentInput, type FilterRecord, library, type Rig, type RigFilter, type RigVersion_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ChoiceListField, NumberField, SelectField, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { formatNight } from "@/lib/format"
import { type RecordAt, sameValue } from "./equipment-sections"
import { useHeldSave } from "./held-save"
import { DeletedElsewhere } from "./parts"
import { settingsWrite } from "./queries"
import { type Components, currentVersion, isDate, opticsOf, sameOptics, today } from "./rig-history"

type ColorChoice = ColorKind | "unknown"
/** A picker's value: a record id, "none", or "kept" for a name saved before records existed. */
type Pick = string

const NONE = "none"
const KEPT = "kept"

interface RigDraft {
  /** A new rig's id, chosen when the dialog opens and sent with every Save, so a retry of a save that committed but whose reply was lost never adds a second rig; null for an edit. */
  createId: string | null
  name: string
  cameraId: Pick
  telescopeId: Pick
  reducerId: Pick
  focalLengthMm: number | null
  pixelSizeUm: number | null
  sensorWidthPx: number | null
  sensorHeightPx: number | null
  colorKind: ColorChoice
  /** The start date of the version a changed optics adds, YYYY-MM-DD. */
  validFrom: string
}

const RIG_PATHS: FieldPaths<keyof RigDraft> = {
  name: "name",
  focalLengthMm: "focalLengthMm",
  pixelSizeUm: "pixelSizeUm",
  sensorWidthPx: "sensorWidthPx",
  sensorHeightPx: "sensorHeightPx",
  validFrom: "validFrom",
}

const RIG_FIELDS = ["name", "cameraId", "telescopeId", "reducerId", "focalLengthMm", "pixelSizeUm", "sensorWidthPx", "sensorHeightPx", "colorKind"] as const satisfies readonly (keyof RigDraft)[]

const positive = (value: number | null) => value === null || (Number.isFinite(value) && value > 0)
const wholePositive = (value: number | null) => value === null || (Number.isInteger(value) && value > 0)
const idOf = (pick: Pick) => (pick === NONE || pick === KEPT ? null : pick)

/** The rig's current picks: its current version's records, else the record whose name it saved, else that name as kept. */
function draftOf(rig: Rig | null, version: RigVersion_Serialize | undefined, components: Components): RigDraft {
  const e = rig?.equipment
  const camera = version?.optics.cameraId ?? components.cameras.find((c) => c.model === e?.camera || c.alias === e?.camera)?.id
  const telescope = version?.optics.telescopeId ?? components.telescopes.find((t) => t.name === e?.telescope)?.id
  return {
    createId: rig ? null : crypto.randomUUID(),
    name: e?.name ?? "",
    cameraId: camera ?? (e?.camera ? KEPT : NONE),
    telescopeId: telescope ?? (e?.telescope ? KEPT : NONE),
    reducerId: version?.optics.reducerId ?? NONE,
    focalLengthMm: e?.focalLengthMm ?? null,
    pixelSizeUm: e?.pixelSizeUm ?? null,
    sensorWidthPx: e?.sensorWidthPx ?? null,
    sensorHeightPx: e?.sensorHeightPx ?? null,
    colorKind: e?.colorKind ?? "unknown",
    validFrom: today(),
  }
}

function inputOf(id: string | null, draft: RigDraft, rig: Rig | null, components: Components): EquipmentInput {
  const camera = components.cameras.find((c) => c.id === draft.cameraId)
  const telescope = components.telescopes.find((t) => t.id === draft.telescopeId)
  return {
    id,
    name: draft.name.trim(),
    camera: draft.cameraId === KEPT ? (rig?.equipment.camera ?? null) : camera ? camera.model : null,
    telescope: draft.telescopeId === KEPT ? (rig?.equipment.telescope ?? null) : (telescope?.name ?? null),
    focalLengthMm: draft.focalLengthMm,
    pixelSizeUm: draft.pixelSizeUm,
    sensorWidthPx: draft.sensorWidthPx,
    sensorHeightPx: draft.sensorHeightPx,
    colorKind: draft.colorKind === "unknown" ? null : draft.colorKind,
  }
}

export function RigDialog({
  rig,
  gone,
  open,
  onOpenChange,
  components,
  versions,
}: {
  rig: Rig | null
  gone: boolean
  open: boolean
  onOpenChange: (open: boolean) => void
  components: Components
  /** The rig's versions as read, oldest first; undefined while unread. */
  versions: readonly RigVersion_Serialize[] | undefined
}) {
  const m = useMessages()
  const client = useQueryClient()
  const current = currentVersion(versions)
  const { values, set, shown, refusing } = useDialogForm<RigDraft>(open, () => draftOf(rig, current, components))
  const save = useHeldSave<RigDraft, RecordAt, Equipment>(() => ({ draft: values, at: { id: rig?.equipment.id ?? values.createId, revision: rig ? rig.equipment.decisionRevision : null } }))
  // The version this Save adds, its id kept until it is saved; and the rig as last saved by this dialog, with the draft it sent.
  const pending = useRef<{ id: string; rigSaved: { id: string; draft: RigDraft } | null } | null>(null)
  const optics = opticsOf(idOf(values.cameraId), idOf(values.telescopeId), values.focalLengthMm, idOf(values.reducerId))
  const picked = optics.cameraId !== null || optics.telescopeId !== null || optics.reducerId !== null
  const addsVersion = current ? !sameOptics(optics, current.optics) : picked
  const label = m.settings_save()
  const clash = addsVersion && (versions ?? []).some((version) => version.validFrom === values.validFrom)
  const errors = {
    name: values.name.trim() ? undefined : m.settings_name_required(),
    // A new rig needs a focal length; a saved one read without it stays Unknown.
    focalLengthMm: positive(values.focalLengthMm) && !(rig === null && values.focalLengthMm === null) ? undefined : m.equipment_error_mm(),
    pixelSizeUm: positive(values.pixelSizeUm) ? undefined : m.equipment_error_microns(),
    sensorWidthPx: wholePositive(values.sensorWidthPx) ? undefined : m.equipment_error_whole_pixels(),
    sensorHeightPx: wholePositive(values.sensorHeightPx) ? undefined : m.equipment_error_whole_pixels(),
    validFrom: !addsVersion ? undefined : !isDate(values.validFrom) ? m.equipment_error_date() : clash ? m.equipment_error_version_date() : undefined,
  }
  const kinds: { value: ColorChoice; label: string }[] = [
    { value: "unknown", label: m.status_not_set() },
    { value: "mono", label: m.equipment_mono() },
    { value: "osc", label: m.equipment_osc_colour() },
  ]
  const none = { value: NONE, label: m.equipment_no_reducer() }
  const kept = (name: string | null | undefined) => (name ? [{ value: KEPT, label: name }] : [])
  const cameraOptions = [none, ...kept(rig?.equipment.camera && values.cameraId === KEPT ? rig.equipment.camera : null), ...components.cameras.map((c) => ({ value: c.id, label: c.alias ?? c.model }))]
  const telescopeOptions = [none, ...kept(rig?.equipment.telescope && values.telescopeId === KEPT ? rig.equipment.telescope : null), ...components.telescopes.map((t) => ({ value: t.id, label: t.name }))]
  const reducerOptions = [none, ...components.reducers.map((r) => ({ value: r.id, label: r.name }))]

  /** Picking a telescope or reducer sets the focal length to theirs: the telescope's, times the reducer's factor. */
  function pickOptics(next: { telescopeId?: Pick; reducerId?: Pick }) {
    const telescopeId = next.telescopeId ?? values.telescopeId
    const reducerId = next.reducerId ?? values.reducerId
    const native = components.telescopes.find((t) => t.id === telescopeId)?.focalLengthMm ?? null
    const factor = components.reducers.find((r) => r.id === reducerId)?.factor ?? 1
    set({ ...next, ...(native === null ? {} : { focalLengthMm: Math.round(native * factor * 100) / 100 }) })
  }

  async function saveRig(): Promise<ActionResult<unknown>> {
    const saved = pending.current?.rigSaved ?? null
    // The rig saved already, from this same draft: only the version is left to send.
    let rigId = saved && RIG_FIELDS.every((field) => sameValue(field, saved.draft, values)) ? saved.id : null
    if (rigId === null) {
      const result = await settingsWrite(client, () =>
        save(values, {
          command: "librarySaveEquipment",
          fields: RIG_FIELDS,
          same: sameValue,
          send: (draft, at) => {
            const input = inputOf(at.id, draft, rig, components)
            return (id) => library.librarySaveEquipment(input, at.revision, id)
          },
          read: async (at, reply) => {
            const id = reply?.id ?? at.id
            const read = await library.libraryListRigFilters()
            if (!read.ok) return read
            const saved = read.data.find((r) => r.equipment.id === id)
            // The version this Save adds is not saved yet: the picks stay as sent, not as the old version reads them.
            const picks = addsVersion ? { cameraId: values.cameraId, telescopeId: values.telescopeId, reducerId: values.reducerId } : {}
            return { ok: true, data: saved ? { draft: { ...draftOf(saved, current, components), ...picks, createId: null, validFrom: values.validFrom }, at: { id: saved.equipment.id, revision: saved.equipment.decisionRevision } } : null }
          },
          set,
        }),
      )
      if (!result.ok) return result
      if (!addsVersion) {
        pending.current = null
        return result
      }
      rigId = result.data.id
    }
    pending.current = { id: pending.current?.id ?? crypto.randomUUID(), rigSaved: { id: rigId, draft: values } }
    const version = { id: pending.current.id, rigId, validFrom: values.validFrom, optics, rotator: current?.rotator ?? "unknown" }
    const added = await settingsWrite(client, () => library.libraryAddRigVersion(version))
    if (added.ok) pending.current = null
    return added
  }

  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={rig ? m.settings_edit_title({ name: rig.equipment.name }) : m.settings_add_rig()}
      confirm={{ id: "save-rig", label, kind: "primary", unavailable: blockedByErrors(m, label, errors), run: () => refusing(saveRig(), RIG_PATHS) }}
    >
      {gone && rig ? <DeletedElsewhere name={rig.equipment.name} /> : null}
      <TextField label={m.equipment_rig_name()} value={values.name} onChange={(name) => set({ name })} error={shown(errors, "name")} autoFocus />
      <SelectField<Pick> label={m.equipment_camera()} value={values.cameraId} options={cameraOptions} onChange={(cameraId) => set({ cameraId })} />
      <SelectField<ColorChoice> label={m.equipment_camera_kind()} value={values.colorKind} options={kinds} onChange={(colorKind) => set({ colorKind })} />
      <SelectField<Pick> label={m.equipment_telescope()} value={values.telescopeId} options={telescopeOptions} onChange={(telescopeId) => pickOptics({ telescopeId })} />
      <SelectField<Pick> label={m.equipment_reducer()} value={values.reducerId} options={reducerOptions} onChange={(reducerId) => pickOptics({ reducerId })} />
      <NumberField label={m.equipment_native_focal_length()} min={1} step={1} value={values.focalLengthMm} onChange={(focalLengthMm) => set({ focalLengthMm })} error={shown(errors, "focalLengthMm")} />
      <NumberField label={m.equipment_pixel_size()} min={0.1} step={0.01} value={values.pixelSizeUm} onChange={(pixelSizeUm) => set({ pixelSizeUm })} error={shown(errors, "pixelSizeUm")} />
      <NumberField label={m.equipment_sensor_width()} min={1} step={1} value={values.sensorWidthPx} onChange={(sensorWidthPx) => set({ sensorWidthPx })} error={shown(errors, "sensorWidthPx")} />
      <NumberField label={m.equipment_sensor_height()} min={1} step={1} value={values.sensorHeightPx} onChange={(sensorHeightPx) => set({ sensorHeightPx })} error={shown(errors, "sensorHeightPx")} />
      {addsVersion ? (
        <TextField
          label={m.equipment_version_from()}
          description={current ? m.equipment_version_from_help({ night: formatNight(current.validFrom, true) }) : undefined}
          inputMode="numeric"
          value={values.validFrom}
          onChange={(validFrom) => set({ validFrom })}
          error={shown(errors, "validFrom")}
        />
      ) : null}
    </FormDialog>
  )
}

/** Whether the rig selects each filter record, by record id. */
type FilterPick = Record<string, boolean>

/** The rig's filter list as read: its id, revision and the filters it selects. */
interface ListAt {
  id: string
  revision: number
  listed: readonly RigFilter[]
}

/** Every record id the page or the rig knows, records' order first. */
function pickIds(listed: readonly RigFilter[], records: readonly FilterRecord[]): string[] {
  const ids = records.map((r) => r.id)
  return [...ids, ...listed.map((f) => f.id).filter((id) => !ids.includes(id))]
}

function pickOf(rig: Rig, records: readonly FilterRecord[]): { draft: FilterPick; at: ListAt } {
  const listed = rig.filters.filters
  const draft = Object.fromEntries(pickIds(listed, records).map((id) => [id, listed.some((f) => f.id === id)]))
  return { draft, at: { id: rig.equipment.id, revision: rig.filters.revision, listed } }
}

/**
 * Edit filters…: which filter records the rig selects. Each pick is sent by
 * id, so the record keeps its saved name, match values and bands; a record
 * taken off is named as removed at the revision read. Each record merges on
 * its own after a conflict, so a filter another writer added or took off
 * stays as they left it unless the user changed that one too.
 */
export function RigFilterPicker({ rig, gone, open, onOpenChange, records }: { rig: Rig; gone: boolean; open: boolean; onOpenChange: (open: boolean) => void; records: readonly FilterRecord[] }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, refusing } = useDialogForm<FilterPick>(open, () => pickOf(rig, records).draft)
  const held = useHeldSave<FilterPick, ListAt, Rig>(() => pickOf(rig, records))
  const label = m.settings_save()
  const ids = [...new Set([...pickIds(rig.filters.filters, records), ...Object.keys(values)])]
  const save = () =>
    settingsWrite(client, () =>
      held(values, {
        command: "rigFiltersSave",
        fields: ids,
        same: (field, a, b) => (a[field] ?? false) === (b[field] ?? false),
        send: (draft, at) => {
          const known = new Map<string, { name: string; matchValues: string[]; bands: RigFilter["bands"]; revision: number }>()
          for (const f of at.listed) known.set(f.id, { ...f, revision: 1 })
          for (const r of records) known.set(r.id, r)
          const filters = ids.flatMap((id) => {
            const record = known.get(id)
            return draft[id] && record ? [{ id, createId: null, name: record.name, matchValues: record.matchValues, bands: record.bands }] : []
          })
          const removed = at.listed.filter((f) => !draft[f.id]).map((f) => ({ id: f.id, revision: known.get(f.id)?.revision ?? 1 }))
          return (submissionId) => library.rigFiltersSave(at.id, filters, at.revision, [], removed, submissionId)
        },
        read: async (at) => {
          const read = await library.libraryListRigFilters()
          if (!read.ok) return read
          const now = read.data.find((r) => r.equipment.id === at.id)
          return { ok: true, data: now ? pickOf(now, records) : null }
        },
        set,
      }),
    )
  const names = new Map([...rig.filters.filters.map((f) => [f.id, f.name] as const), ...records.map((r) => [r.id, r.name] as const)])
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.equipment_filters_title({ name: rig.equipment.name })}
      confirm={{ id: "save-rig-filters", label, kind: "primary", run: () => refusing(save(), {}) }}
    >
      {gone ? <DeletedElsewhere name={rig.equipment.name} /> : null}
      <ChoiceListField<string>
        label={m.equipment_filters()}
        value={ids.filter((id) => values[id])}
        options={ids.map((id) => ({ value: id, label: names.get(id) ?? id }))}
        empty={m.tonight_no_filters()}
        onChange={(picked) => set(Object.fromEntries(ids.map((id) => [id, picked.includes(id)])))}
      />
    </FormDialog>
  )
}
