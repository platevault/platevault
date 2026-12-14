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
 * A version refused for good after this dialog saved an edited rig puts back
 * only what this dialog changed on it (rig-ownership.ts): the undo reads the
 * rig again and writes over it as read, so a field another editor saved since
 * stays as they saved it, and a notice names it. If that undo fails, a notice
 * says the rig is saved without its version; Cancel tries the undo once more
 * and closes either way, with a notice when the rig is still left so.
 * After a lost rig reply, a pick saved by another editor since is kept, and
 * the version records the picks that lost write sent, unless changed since.
 *
 * A new rig needs a focal length (J15 S3); a saved rig read without one
 * keeps it blank, as Unknown. Edit filters… is rig-filter-picker.tsx.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useRef, useState } from "react"
import { type ActionResult, type ColorKind, type Equipment, type EquipmentInput, library, type Rig, type RigVersion_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { Notice, toast } from "@/components/app/feedback"
import { NumberField, SelectField, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { formatList, formatNight } from "@/lib/format"
import { rigVersionsQuery } from "./equipment-queries"
import { type RecordAt, sameValue } from "./equipment-sections"
import { conflictOf, useHeldSave } from "./held-save"
import { DeletedElsewhere } from "./parts"
import { mayHaveCommitted, settingsWrite } from "./queries"
import { afterRead, afterWrite, type Owned, undoOf } from "./rig-ownership"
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

/** The fields a rig version records. */
const OPTICS_FIELDS = ["cameraId", "telescopeId", "reducerId", "focalLengthMm"] as const satisfies readonly (keyof RigDraft)[]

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

/** A saved rig as the write that puts it back. */
function recordInput(e: Equipment): EquipmentInput {
  return { id: e.id, name: e.name, camera: e.camera, telescope: e.telescope, focalLengthMm: e.focalLengthMm, pixelSizeUm: e.pixelSizeUm, sensorWidthPx: e.sensorWidthPx, sensorHeightPx: e.sensorHeightPx, colorKind: e.colorKind }
}

/** The fields of a saved rig an undo can put back. */
const RECORD_FIELDS = ["name", "camera", "telescope", "focalLengthMm", "pixelSizeUm", "sensorWidthPx", "sensorHeightPx", "colorKind"] as const satisfies readonly (keyof Equipment)[]
type RecordField = (typeof RECORD_FIELDS)[number]

/** A saved rig's camera and telescope: its version's record while that record still has the rig's name, else the record with that name. */
function picksNamed(saved: Rig, version: RigVersion_Serialize | undefined, components: Components): { cameraId: Pick; telescopeId: Pick } {
  const byVersion = draftOf(saved, version, components)
  const byName = draftOf(saved, undefined, components)
  const camera = components.cameras.find((c) => c.id === byVersion.cameraId)
  const telescope = components.telescopes.find((t) => t.id === byVersion.telescopeId)
  return {
    cameraId: camera && (camera.model === saved.equipment.camera || camera.alias === saved.equipment.camera) ? byVersion.cameraId : byName.cameraId,
    telescopeId: telescope && telescope.name === saved.equipment.telescope ? byVersion.telescopeId : byName.telescopeId,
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
  versions: versionsRead,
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
  // A rig this dialog created reads its own versions, so a version saved for it counts while the dialog stays open.
  const [createdId, setCreatedId] = useState<string | null>(null)
  const created = useQuery({ ...rigVersionsQuery(createdId ?? ""), enabled: rig === null && createdId !== null })
  const versions = rig === null && createdId !== null ? created.data : versionsRead
  const current = currentVersion(versions)
  const { values, set, shown, refusing } = useDialogForm<RigDraft>(open, () => draftOf(rig, current, components))
  const save = useHeldSave<RigDraft, RecordAt, Equipment>(() => ({ draft: values, at: { id: rig?.equipment.id ?? values.createId, revision: rig ? rig.equipment.decisionRevision : null } }))
  // The draft the held rig write sent: a Retry of a lost reply sends that write again, so it outlives one Save. The version records it.
  const sentDraft = useRef<RigDraft | null>(null)
  // The draft of a rig write whose reply was lost: the version that write owes records its picks, not ones merged in since.
  const lostSent = useRef<RigDraft | null>(null)
  // What this dialog's own writes changed on the rig, per field (rig-ownership.ts); every write and read updates it.
  // `over` is the record the held write was built over; `yielded` the fields another editor saved since this dialog did.
  const own = useRef<Owned<Equipment>>({})
  const yielded = useRef(new Set<RecordField>())
  const over = useRef<Equipment | null>(null)
  const base = useRef<Equipment | null>(rig?.equipment ?? null)
  // The fields an undo left as another editor saved them.
  const [keptFields, setKeptFields] = useState<RecordField[]>([])
  // The same fields from the last undo, for Cancel's notice once the dialog is gone.
  const keptNow = useRef<RecordField[]>([])
  // The undo of a rig whose version was refused failed: the rig stays saved without that version, and Cancel tries the undo once more.
  const [rigAhead, setRigAhead] = useState(false)
  const ahead = useRef(false)
  const markAhead = (next: boolean) => {
    ahead.current = next
    setRigAhead(next)
  }
  const repairing = useRef(false)
  // The date a version whose reply was lost was saved from, once a changed draft kept the dialog open.
  const [savedFrom, setSavedFrom] = useState<string | null>(null)
  // The version this Save adds, its id kept until it is saved; the rig as last saved by this dialog, with the draft it sent; and the version sent, once its reply was lost.
  const pending = useRef<{ id: string; rigSaved: { id: string; draft: RigDraft; written: RigDraft; revision: number } | null; unsettled?: RigVersion_Serialize } | null>(null)
  const optics = opticsOf(idOf(values.cameraId), idOf(values.telescopeId), values.focalLengthMm, idOf(values.reducerId))
  const picked = optics.cameraId !== null || optics.telescopeId !== null || optics.reducerId !== null
  // The optics as the dialog opened on the rig: a gap the rig had then from its version (a focal length saved elsewhere) is no edit, so a rename adds no version (PLAN-EQ-FR-07).
  const [opened] = useState(() => ({ draft: draftOf(rig, current, components), versionId: current?.id }))
  // Once another version is current (one this dialog saved, or one a merge read), the comparison is with that version alone.
  const unedited = opened.versionId === current?.id && sameOptics(optics, opticsOf(idOf(opened.draft.cameraId), idOf(opened.draft.telescopeId), opened.draft.focalLengthMm, idOf(opened.draft.reducerId)))
  const addsVersion = current ? !unedited && !sameOptics(optics, current.optics) : picked
  const label = m.settings_save()
  // A version whose reply was lost is this Save's own: its date is no clash until it settles.
  const clash = addsVersion && (versions ?? []).some((version) => version.validFrom === values.validFrom && version.id !== pending.current?.unsettled?.id)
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
      // A definite refusal: the version was never saved, so the next Save sends the draft as it is then.
      if (!again.ok && !mayHaveCommitted(again) && pending.current) {
        pending.current = { ...pending.current, id: crypto.randomUUID(), unsettled: undefined }
        await undoRig()
      }
      if (!again.ok) return again
      const typedThen = pending.current?.rigSaved?.draft
      pending.current = null
      settleOwn()
      // The draft changed since, its date included: the saved version is named, and the change waits for the next Save, over the versions as read now.
      const changed = typedThen && (!RIG_FIELDS.every((field) => sameValue(field, typedThen, values)) || unsettled.validFrom !== values.validFrom)
      if (!changed) return again
      setSavedFrom(unsettled.validFrom)
      return conflictOf("libraryAddRigVersion", null, null)
    }
    const saved = pending.current?.rigSaved ?? null
    // The rig saved already, from this same draft: only the version is left to send.
    let rigId = saved && RIG_FIELDS.every((field) => sameValue(field, saved.draft, values)) ? saved.id : null
    // The draft the rig was saved from, after any merge: the version records its optics.
    let rigDraft = values
    // The draft the rig write that settled sent: the version records its optics, as the rig has them.
    let written = saved?.written ?? values
    let revision = saved?.revision ?? 0
    if (rigId === null) {
      const result = await settingsWrite(client, () =>
        save(values, {
          command: "librarySaveEquipment",
          fields: RIG_FIELDS,
          same: sameValue,
          send: (draft, at) => {
            const input = inputOf(at.id, draft, rig, components)
            sentDraft.current = draft
            over.current = base.current
            return (id) => library.librarySaveEquipment(input, at.revision, id)
          },
          read: async (at, reply) => {
            const id = reply?.id ?? at.id
            const read = await library.libraryListRigFilters()
            if (!read.ok) return read
            const saved = read.data.find((r) => r.equipment.id === id)
            if (!saved) return { ok: true, data: null }
            // The picks as saved come from the rig's versions as read now, not as the dialog opened on them.
            const versionsNow = await library.libraryListRigVersions(saved.equipment.id)
            if (!versionsNow.ok) return versionsNow
            // This dialog's write landed: each field it changed is ours to put back. Every read, after a conflict too,
            // lets go of a field saved since as another value. A write counts once, though a failed read reads it again.
            if (reply && over.current) {
              track(afterWrite(own.current, RECORD_FIELDS, over.current, reply))
              over.current = null
            }
            track(afterRead(own.current, RECORD_FIELDS, saved.equipment))
            base.current = saved.equipment
            // Once the rig is saved, the version it awaits is not: while no other write landed since, the picks read as sent.
            // After another editor's write they read as that rig names them; after a conflict, as saved.
            const sent = sentDraft.current
            const ours = reply !== null && reply.decisionRevision === saved.equipment.decisionRevision
            const picks = addsVersion && ours && sent ? { cameraId: sent.cameraId, telescopeId: sent.telescopeId, reducerId: sent.reducerId } : reply && !ours ? picksNamed(saved, currentVersion(versionsNow.data), components) : {}
            return { ok: true, data: { draft: { ...draftOf(saved, currentVersion(versionsNow.data), components), ...picks, createId: null, validFrom: values.validFrom }, at: { id: saved.equipment.id, revision: saved.equipment.decisionRevision } } }
          },
          set: (draft) => {
            rigDraft = draft
            set(draft)
          },
        }),
      )
      if (!result.ok) {
        if (mayHaveCommitted(result)) lostSent.current ??= sentDraft.current
        else lostSent.current = null
        return result
      }
      if (rig === null) setCreatedId(result.data.id)
      const lost = lostSent.current
      lostSent.current = null
      if (!addsVersion) {
        pending.current = null
        settleOwn()
        return result
      }
      rigId = result.data.id
      revision = result.data.decisionRevision
      const last = sentDraft.current ?? values
      // After a lost reply, each optic the user left as that write sent it is recorded as sent; one changed since, as written last.
      written = lost ? { ...last, ...Object.fromEntries(OPTICS_FIELDS.map((field) => [field, sameValue(field, values, lost) ? lost[field] : last[field]])) } : last
    }
    pending.current = { id: pending.current?.id ?? crypto.randomUUID(), rigSaved: { id: rigId, draft: rigDraft, written, revision } }
    const savedOptics = opticsOf(idOf(written.cameraId), idOf(written.telescopeId), written.focalLengthMm, idOf(written.reducerId))
    const version = { id: pending.current.id, rigId, validFrom: values.validFrom, optics: savedOptics, rotator: current?.rotator ?? "unknown" }
    const added = await settingsWrite(client, () => library.libraryAddRigVersion(version))
    if (added.ok) {
      pending.current = null
      settleOwn()
    } else if (mayHaveCommitted(added)) pending.current = { ...pending.current, unsettled: version }
    else await undoRig()
    return added
  }

  /** Takes the ownership a write or read left, and remembers each field another editor took. */
  function track(next: { owned: Owned<Equipment>; yielded: RecordField[] }) {
    own.current = next.owned
    for (const field of next.yielded) yielded.current.add(field)
  }

  /** The rig and its version are saved together: nothing of this dialog's is left to put back. */
  function settleOwn() {
    own.current = {}
    yielded.current.clear()
    markAhead(false)
  }

  /**
   * After a version refused for good, puts back the fields this dialog changed on an edited rig and still holds, over the
   * rig as read now, so the rig and its versions never part and a field another editor saved since stays. A new rig stays,
   * with no version. A failed read or write keeps the rig saved and says so. True once nothing of this dialog's is left unversioned.
   */
  async function undoRig(): Promise<boolean> {
    const saved = pending.current?.rigSaved
    keptNow.current = []
    if (!saved || rig === null) return true
    const done = (equipment: Equipment | null) => {
      pending.current = pending.current ? { ...pending.current, rigSaved: null } : null
      keptNow.current = RECORD_FIELDS.filter((field) => yielded.current.has(field))
      setKeptFields(keptNow.current)
      settleOwn()
      if (equipment) {
        base.current = equipment
        save.reset({ draft: draftOf({ ...rig, equipment }, current, components), at: { id: equipment.id, revision: equipment.decisionRevision } })
      }
      return true
    }
    if (Object.keys(own.current).length === 0) return done(null)
    const read = await library.libraryListRigFilters()
    const now = read.ok ? read.data.find((r) => r.equipment.id === saved.id)?.equipment : undefined
    // A rig deleted since has nothing to put back.
    if (read.ok && !now) return done(null)
    if (!now) {
      markAhead(true)
      return false
    }
    track(afterRead(own.current, RECORD_FIELDS, now))
    if (Object.keys(own.current).length === 0) return done(now)
    const undo = await settingsWrite(client, () => library.librarySaveEquipment(recordInput(undoOf(own.current, RECORD_FIELDS, now)), now.decisionRevision, crypto.randomUUID()))
    if (!undo.ok) {
      markAhead(true)
      return false
    }
    return done(undo.data)
  }

  /** Cancel while the rig is saved without its version tries the undo once more, then closes; a notice says what is left. */
  function changeOpen(next: boolean) {
    if (next || !ahead.current) return onOpenChange(next)
    if (repairing.current) return
    repairing.current = true
    const name = base.current?.name ?? values.name.trim()
    void undoRig().then((undone) => {
      repairing.current = false
      onOpenChange(false)
      if (!undone) toast({ message: m.equipment_rig_closed_without_version({ name }) })
      else if (keptNow.current.length > 0) toast({ message: keptMessage(keptNow.current) })
    })
  }

  const fieldLabel: Record<RecordField, string> = {
    name: m.equipment_rig_name(),
    camera: m.equipment_camera(),
    telescope: m.equipment_telescope(),
    focalLengthMm: m.equipment_native_focal_length(),
    pixelSizeUm: m.equipment_pixel_size(),
    sensorWidthPx: m.equipment_sensor_width(),
    sensorHeightPx: m.equipment_sensor_height(),
    colorKind: m.equipment_camera_kind(),
  }
  const keptMessage = (fields: readonly RecordField[]) => m.equipment_rig_kept_other_edits({ fields: formatList(fields.map((field) => fieldLabel[field])) })

  return (
    <FormDialog
      open={open}
      onOpenChange={changeOpen}
      title={rig ? m.settings_edit_title({ name: rig.equipment.name }) : m.settings_add_rig()}
      confirm={{ id: "save-rig", label, kind: "primary", unavailable: blockedByErrors(m, label, errors), run: () => refusing(saveRig(), RIG_PATHS) }}
    >
      {gone && rig ? <DeletedElsewhere name={rig.equipment.name} /> : null}
      {rigAhead ? <Notice tone="warning" title={m.equipment_rig_saved_without_version()} /> : null}
      {keptFields.length > 0 ? <Notice tone="info" title={keptMessage(keptFields)} /> : null}
      {savedFrom ? <Notice tone="info" title={m.equipment_version_saved_from({ night: formatNight(savedFrom, true) })} /> : null}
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
