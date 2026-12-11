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
 * rig again first. A version whose reply was lost is sent again unchanged
 * before any other write; if the draft changed meanwhile, that Save ends as a
 * conflict, and the next one saves the change over the versions read again.
 *
 * A new rig needs a focal length (J15 S3); a saved rig read without one
 * keeps it blank, as Unknown. Edit filters… is rig-filter-picker.tsx.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useRef } from "react"
import { type ActionResult, type ColorKind, type Equipment, type EquipmentInput, library, type Rig, type RigVersion_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { NumberField, SelectField, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { formatNight } from "@/lib/format"
import { type RecordAt, sameValue } from "./equipment-sections"
import { conflictOf, useHeldSave } from "./held-save"
import { DeletedElsewhere } from "./parts"
import { mayHaveCommitted, settingsWrite } from "./queries"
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
  // The version this Save adds, its id kept until it is saved; the rig as last saved by this dialog, with the draft it sent; and the version sent, once its reply was lost.
  const pending = useRef<{ id: string; rigSaved: { id: string; draft: RigDraft } | null; unsettled?: RigVersion_Serialize } | null>(null)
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
    // A version whose reply was lost may be saved: it is sent again as it was, before any other write, so a changed draft never meets it.
    const unsettled = pending.current?.unsettled
    if (unsettled) {
      const again = await settingsWrite(client, () => library.libraryAddRigVersion(unsettled))
      if (!again.ok) return again
      const sentDraft = pending.current?.rigSaved?.draft
      pending.current = null
      // The draft changed since: it is saved by the next Save, over the versions as read now.
      return sentDraft && !RIG_FIELDS.every((field) => sameValue(field, sentDraft, values)) ? conflictOf("libraryAddRigVersion", null, null) : again
    }
    const saved = pending.current?.rigSaved ?? null
    // The rig saved already, from this same draft: only the version is left to send.
    let rigId = saved && RIG_FIELDS.every((field) => sameValue(field, saved.draft, values)) ? saved.id : null
    let sentPicks: Partial<RigDraft> = {}
    if (rigId === null) {
      const result = await settingsWrite(client, () =>
        save(values, {
          command: "librarySaveEquipment",
          fields: RIG_FIELDS,
          same: sameValue,
          send: (draft, at) => {
            const input = inputOf(at.id, draft, rig, components)
            sentPicks = { cameraId: draft.cameraId, telescopeId: draft.telescopeId, reducerId: draft.reducerId }
            return (id) => library.librarySaveEquipment(input, at.revision, id)
          },
          read: async (at, reply) => {
            const id = reply?.id ?? at.id
            const read = await library.libraryListRigFilters()
            if (!read.ok) return read
            const saved = read.data.find((r) => r.equipment.id === id)
            // Once the rig is saved, the version it awaits is not: the picks read as sent, not as the old version names them. After a conflict they read as saved.
            const picks = addsVersion && reply ? sentPicks : {}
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
    else if (mayHaveCommitted(added)) pending.current = { ...pending.current, unsettled: version }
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
