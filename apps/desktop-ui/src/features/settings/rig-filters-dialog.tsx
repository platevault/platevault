/**
 * Settings › Equipment › Edit filters… (PLAN-EQ-FR-01, PLAN-EQ-FR-02): a
 * rig's filter list, saved whole over the list's revision
 * (`rig_filters_save`). Each filter has a name (`\n` and `\r` for a line
 * break, which the one-line field cannot hold, `\\` for a backslash), the
 * FITS FILTER values it matches (comma-separated, escaped as the name, and
 * `\,` for a comma inside a value) and the bands it passes, at least one.
 * What is compared and sent is what the library saves: names trimmed as
 * Rust trims, bands in `Band` order, and FILTER values as the library itself
 * normalizes them (`library_normalize_filter_values`: trimmed, empties
 * dropped, a value repeated in one filter kept at its first spelling), so the
 * webview's Unicode tables never decide whether a list changed.
 *
 * A filter is a record other rigs may select too. The list save selects
 * records by id and keeps their saved fields, so a listed filter's edit goes
 * with the list save as an edit of its record, holding only the fields the
 * user changed, at the revision the record had while those fields still read
 * as the dialog last read them. The library saves the edits and the list in
 * one transaction: a field edited elsewhere since is a conflict, never
 * overwritten, and any refusal saves no record and no rig's list. A field the
 * user did not change is never sent nor parsed again, so an edit made
 * elsewhere to it stays. A filter added here is created by the list save.
 *
 * The list is saved over the revision the dialog read it at, never a later
 * one the page read meanwhile, so a filter another save added is never
 * dropped unseen. After a conflict the dialog reads the rig again and takes
 * that read's order: each filter's comparison snapshot takes the record as
 * read, and so does each field the user left or changed back to the old
 * snapshot. A filter added elsewhere joins in its saved place, one removed
 * elsewhere leaves it unless the user changed it (then it stays only while the
 * change does: undone, it is not selected again), and the user's own edits,
 * additions and removals stay. Save then saves them over that read. Any
 * refusal keeps the dialog and the draft (PLAN-EQ-FR-06).
 *
 * A save that may have committed (its reply was lost) is settled before
 * anything else: the next Save sends it again exactly as sent, with the
 * same submission id, so the library answers a committed save with its
 * recorded result and writes nothing, never undoing a rename or a
 * deselection another writer saved since. The dialog then reads the rig and
 * merges three ways (held-save.ts): the edits made after that save was sent
 * stay, a field also saved since as another value, or an edit of a filter
 * another save took off this rig, is a conflict the dialog reports with the
 * edit kept, and when there are no edits it closes. A failed read after a
 * conflict keeps the dialog and the edits, and the next Save sends again. A
 * failed read after a save that succeeded leaves the dialog unsure what the
 * rig now holds, so it locks: no field, Add, Remove or Save until Reload
 * reads the rig and rebuilds the draft from it (or Cancel). The library checks
 * the rest, such as a FILTER value two filters both match, and its refusal
 * shows in the dialog.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useRef } from "react"
import { Plus, RotateCw, X } from "lucide-react"
import { type ActionResult, type Band, library, type Rig, type RigFilter, type RigFilterEditInput, type RigFilterInput, type RigFilterRemovalInput } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton, IconButton } from "@/components/app/actions"
import { Box } from "@/components/app/box"
import { ChoiceListField, FieldGroup, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { conflictOf } from "./held-save"
import { DeletedElsewhere } from "./parts"
import { isConflict, mayHaveCommitted, settingsWrite } from "./queries"
import { formatName, formatValues, parseName, parseValues } from "./rig-filter-text"

/** Every band, in `Band` order: the order the library keeps a filter's bands in. */
const BANDS: readonly Band[] = ["L", "R", "G", "B", "Ha", "SII", "OIII"]

type FilterField = "name" | "matchValues" | "bands"
const FIELDS: readonly FilterField[] = ["name", "matchValues", "bands"]
type FilterFields = Omit<RigFilterInput, "id" | "createId">

interface FilterDraft {
  /** Stable while the dialog is open: the filter's id, or `new-{n}` for one added here. */
  key: string
  id: string | null
  /**
   * For a filter added here (`id` null): the id its record takes, chosen once
   * and sent with every Save until the list is read again, so a retry of a
   * save that committed but whose reply was lost selects the record that save
   * created instead of adding a second filter. Null for a listed filter.
   */
  createId: string | null
  /** As typed, escaped by `formatName`. */
  name: string
  /** As typed: FILTER values joined by `formatValues`. */
  matchValues: string
  bands: Band[]
  /** False for a filter just added and not yet changed, so it opens without messages. */
  edited: boolean
  /** The fields the user changed here; only these are ever parsed again or sent as a record edit. */
  touched: FilterField[]
  /** A listed filter's record as the dialog last read it (on open, then after a conflict); null for one added here. */
  base: FilterFields | null
  /** Kept only for the user's edit after another save took it off this rig: once that edit is undone, Save drops it. */
  retained: boolean
}

interface FiltersDraft {
  filters: FilterDraft[]
  /** The next `new-{n}` key. */
  next: number
  /** The list's revision as the dialog last read it: the one Save sends. */
  listRevision: number
  /** The ids the list held at that read, to tell a filter added elsewhere from one the user removed. */
  listed: string[]
  /**
   * The listed filters the user removed here, each with its record as last
   * read (or as the settled save sent it). A field saved since as another
   * value is a conflict, reported before any list write. Save sends each
   * removal at its record's revision as read, and the library checks it in
   * the write, so a rename saved after that read is a conflict too. The
   * removal stays and the next Save, over the record as read then, takes the
   * filter off.
   */
  removed: Removal[]
  /**
   * True after a save that succeeded but whose follow-up read failed: what
   * the rig holds is unknown here, so nothing can be edited or saved until
   * Reload rebuilds the draft from the rig as read.
   */
  reload: boolean
}

interface Removal {
  key: string
  id: string
  base: FilterFields
}

function fieldsOf(f: FilterFields): FilterFields {
  return { name: f.name, matchValues: [...f.matchValues], bands: [...f.bands] }
}

function filterDraftOf(f: RigFilter): FilterDraft {
  return { key: f.id, id: f.id, createId: null, name: formatName(f.name), matchValues: formatValues(f.matchValues), bands: [...f.bands], edited: true, touched: [], base: fieldsOf(f), retained: false }
}

function draftOf(rig: Rig): FiltersDraft {
  return { filters: rig.filters.filters.map(filterDraftOf), next: 1, listRevision: rig.filters.revision, listed: rig.filters.filters.map((f) => f.id), removed: [], reload: false }
}

/** The FILTER values each draft typed, keyed by draft key, as the library would save them. */
type WriterValues = ReadonlyMap<string, string[]>

/** Asks the library to normalize every typed FILTER value list, in one call. */
async function writerValues(filters: readonly FilterDraft[]): Promise<ActionResult<WriterValues>> {
  const typed = filters.filter((f) => f.base === null || f.touched.includes("matchValues"))
  if (typed.length === 0) return { ok: true, data: new Map() }
  const read = await library.libraryNormalizeFilterValues(typed.map((f) => parseValues(f.matchValues)))
  if (!read.ok) return read
  return { ok: true, data: new Map(typed.map((f, i) => [f.key, read.data[i] ?? []])) }
}

/** What the list save sends for a filter: a listed filter's untouched fields exactly as read, never parsed again. */
function inputOf(draft: FilterDraft, writer: WriterValues): RigFilterInput {
  const base = draft.base
  const own = (field: FilterField) => base === null || draft.touched.includes(field)
  return {
    id: draft.id,
    createId: draft.id === null ? draft.createId : null,
    name: own("name") || base === null ? parseName(draft.name) : base.name,
    matchValues: own("matchValues") || base === null ? (writer.get(draft.key) ?? []) : base.matchValues,
    bands: own("bands") || base === null ? BANDS.filter((band) => draft.bands.includes(band)) : base.bands,
  }
}

/** Element by element: a value may hold any character, so a joined string would read `["a", "b"]` as `["a\nb"]`. */
function sameField(a: FilterFields, b: FilterFields, field: FilterField): boolean {
  if (field === "name") return a.name === b.name
  const x: readonly string[] = a[field]
  const y: readonly string[] = b[field]
  return x.length === y.length && x.every((value, i) => value === y[i])
}

/** The fields of a listed filter the user changed from its record as last read. */
function changedFields(draft: FilterDraft, input: RigFilterInput): FilterField[] {
  const base = draft.base
  return base === null ? [] : draft.touched.filter((field) => !sameField(input, base, field))
}

/** True when another save changed a field of the removed filter's record since `removal.base`. */
function editedSinceRemoved(record: FilterFields, removal: Removal): boolean {
  return FIELDS.some((field) => !sameField(record, removal.base, field))
}

/**
 * Save the list, at the revision the dialog read it at, with an edit of each
 * listed filter the user changed, holding only the changed fields. The
 * revision passed is the record's while those fields read as last read; once
 * one differs, 0 (no saved record's revision) makes the library answer
 * `conflict`.
 */
async function saveFilters(equipmentId: string, draft: FiltersDraft): Promise<ActionResult<Omit<Pending, "submissionId" | "draft">>> {
  let removed: RigFilterRemovalInput[] = []
  if (draft.removed.length > 0) {
    // A filter the user removed that another save edited since: a conflict, and no list write.
    // Otherwise each removal goes at the record revision read, and the library
    // checks it in the write, so a rename saved after this read is a conflict too.
    const read = await library.libraryListFilters()
    if (!read.ok) return read
    const records = new Map(read.data.map((r) => [r.id, r]))
    if (draft.removed.some((removal) => { const record = records.get(removal.id); return record !== undefined && editedSinceRemoved(record, removal) })) {
      return conflictOf("rigFiltersSave", equipmentId, null)
    }
    // A record gone since goes at revision 0, which no saved record has: the library answers `conflict`.
    removed = draft.removed.map((removal) => ({ id: removal.id, revision: records.get(removal.id)?.revision ?? 0 }))
  }
  const writer = await writerValues(draft.filters)
  if (!writer.ok) return writer
  const inputFor = (f: FilterDraft) => inputOf(f, writer.data)
  // A filter kept only for an edit the user has since undone is not selected again.
  const filters = draft.filters.filter((f) => !f.retained || changedFields(f, inputFor(f)).length > 0)
  const changed = filters.flatMap((f) => {
    const input = inputFor(f)
    const fields = changedFields(f, input)
    return fields.length > 0 && f.id !== null && f.base !== null ? [{ input, id: f.id, base: f.base, fields }] : []
  })
  let edits: RigFilterEditInput[] = []
  if (changed.length > 0) {
    const read = await library.libraryListFilters()
    if (!read.ok) return read
    edits = changed.map(({ input, id, base, fields }) => {
      const record = read.data.find((r) => r.id === id)
      const unchanged = record !== undefined && fields.every((field) => sameField(record, base, field))
      return {
        id,
        revision: unchanged ? record.revision : 0,
        name: fields.includes("name") ? input.name : null,
        matchValues: fields.includes("matchValues") ? input.matchValues : null,
        bands: fields.includes("bands") ? input.bands : null,
      }
    })
  }
  const sent = new Map(filters.map((f) => [f.key, inputFor(f)]))
  const inputs = [...sent.values()]
  return { ok: true, data: { sent, send: (submissionId) => library.rigFiltersSave(equipmentId, inputs, draft.listRevision, edits, removed, submissionId) } }
}

/**
 * A save sent but not settled: its submission id, the request as sent, each
 * listed filter's input as sent (by draft key) and the draft it was built
 * from. Held until the save settles, and sent again unchanged on each Retry.
 */
interface Pending {
  submissionId: string
  send: (submissionId: string) => Promise<ActionResult<Rig>>
  sent: ReadonlyMap<string, RigFilterInput>
  draft: FiltersDraft
}

/**
 * `now` with every filter the settled save sent taking that save as its
 * snapshot: the record it selected or created, with the fields it sent and
 * all fields up for comparison. `rebased` then keeps only what was typed
 * after the send, merges it with what was saved since and counts a field
 * both changed as a conflict.
 */
function sentDraft(held: Pending, now: FiltersDraft): FiltersDraft {
  return {
    ...now,
    listed: [...held.sent.values()].map((input) => (input.id ?? input.createId) as string),
    filters: now.filters.map((f) => {
      const input = held.sent.get(f.key)
      if (input === undefined) return f
      const base = { name: input.name, matchValues: [...input.matchValues], bands: [...input.bands] }
      return { ...f, id: input.id ?? input.createId, createId: null, base, touched: [...FIELDS], retained: false }
    }),
    // A filter removed after the save was sent: its snapshot is the record that save selected.
    removed: now.removed.map((removal) => {
      const input = held.sent.get(removal.key)
      return input === undefined ? removal : { ...removal, base: fieldsOf(input) }
    }),
  }
}

/** True when the user changed anything after the settled save was sent: a field, an added filter or a removed one. */
function editedSince(held: Pending, now: FiltersDraft, merged: FiltersDraft): boolean {
  const keys = new Set(now.filters.map((f) => f.key))
  const before = new Map(held.draft.filters.map((f) => [f.key, f]))
  // A row kept only for an edit that the save left out counts once its fields changed since the send.
  const typedSince = (f: FilterDraft) => {
    const was = before.get(f.key)
    return was === undefined || was.name !== f.name || was.matchValues !== f.matchValues || was.bands.join() !== f.bands.join()
  }
  return (
    [...held.sent.keys()].some((key) => !keys.has(key)) ||
    now.filters.some((f) => !held.sent.has(f.key) && (!f.retained || typedSince(f))) ||
    merged.filters.some((f) => f.touched.length > 0 && (held.sent.has(f.key) || !f.retained))
  )
}

/**
 * The draft over the rig as read again after a conflict, in the order that
 * read saved: each listed filter's snapshot takes the record, and so does
 * every field that no longer differs from the old snapshot (an edit the user
 * undid is no edit, so it is refreshed and no longer counts as changed). A
 * filter added elsewhere joins in its saved place, one the user removed stays
 * out, one removed elsewhere leaves unless the user changed it (then its
 * snapshot takes its record as read now, or it becomes a new filter if the
 * record is gone), and the user's additions follow. The list revision is the one read. Undefined when
 * the read fails.
 */
async function rebased(equipmentId: string, draft: FiltersDraft): Promise<ActionResult<{ draft: FiltersDraft; conflicts: number }>> {
  const read = await library.libraryListRigFilters()
  if (!read.ok) return read
  const rig = read.data.find((r) => r.equipment.id === equipmentId)
  if (rig === undefined) return conflictOf("rigFiltersSave", equipmentId, 0)
  const writer = await writerValues(draft.filters)
  if (!writer.ok) return writer
  let conflicts = 0
  const current = new Map(rig.filters.filters.map((f) => [f.id, f]))
  const merged = (f: FilterDraft, record: FilterFields | undefined): FilterDraft => {
    const input = inputOf(f, writer.data)
    const touched = f.base === null ? f.touched : f.touched.filter((field) => !sameField(input, f.base as FilterFields, field))
    if (record === undefined) return { ...f, touched }
    const mine = (field: FilterField) => touched.includes(field)
    // A field typed here that was also saved since as another value.
    if (f.base !== null && touched.some((field) => !sameField(record, f.base as FilterFields, field) && !sameField(record, input, field))) conflicts += 1
    return {
      ...f,
      touched,
      base: fieldsOf(record),
      name: mine("name") ? f.name : formatName(record.name),
      matchValues: mine("matchValues") ? f.matchValues : formatValues(record.matchValues),
      bands: mine("bands") ? f.bands : [...record.bands],
    }
  }
  const byId = new Map(draft.filters.flatMap((f) => (f.id === null ? [] : [[f.id, f] as const])))
  // A filter added here whose record the list now holds is this dialog's own
  // earlier save that committed though its reply was lost: it is that record,
  // never a second one, and never someone else's addition. Matched by its
  // creation id only, never by equal fields: two people can add identical filters.
  const ownCreated = new Map(draft.filters.flatMap((f) => (f.id === null && f.createId !== null ? [[f.createId, f] as const] : [])))
  // A filter the user removed stays removed while the rig still lists it. Its
  // snapshot takes the record as read now; an edit saved since is a conflict,
  // so the removal never silently wins over it (and nothing is written).
  const removedById = new Map(draft.removed.map((removal) => [removal.id, removal]))
  const removed: Removal[] = []
  const listed = rig.filters.filters.flatMap((record) => {
    const mine = byId.get(record.id)
    if (mine !== undefined) return [{ ...merged(mine, record), retained: false }]
    const created = ownCreated.get(record.id)
    if (created !== undefined) return [{ ...merged({ ...created, id: record.id, createId: null }, record), retained: false }]
    const removal = removedById.get(record.id)
    if (removal !== undefined) {
      if (editedSinceRemoved(record, removal)) conflicts += 1
      removed.push({ ...removal, base: fieldsOf(record) })
    }
    return draft.listed.includes(record.id) ? [] : [filterDraftOf(record)]
  })
  // A filter the user changed that left this rig keeps its edit. Its snapshot
  // comes from its record as read now (the rig list no longer has it), so the
  // next Save compares against the record's current revision, not the old one.
  // If the record is gone everywhere, the edit becomes a new filter.
  const gone = draft.filters.filter((f) => f.id !== null && !current.has(f.id)).map((f) => merged(f, undefined)).filter((f) => f.touched.length > 0)
  let goneElsewhere: FilterDraft[] = []
  if (gone.length > 0) {
    const records = await library.libraryListFilters()
    if (!records.ok) return records
    // An edit of a filter taken off this rig since is kept, off the rig until saved again: a conflict.
    conflicts += gone.length
    const byRecord = new Map(records.data.map((r) => [r.id, r]))
    goneElsewhere = gone.flatMap((f): FilterDraft[] => {
      const record = byRecord.get(f.id as string)
      if (record !== undefined) {
        const kept = merged(f, fieldsOf(record))
        return kept.touched.length > 0 ? [{ ...kept, retained: true }] : []
      }
      // Gone everywhere: the edit is saved as a new filter. The row keeps its
      // last known record and stays marked as kept only for the edit, so
      // undoing that edit drops it instead of adding it as new.
      return [{ ...f, id: null, createId: crypto.randomUUID(), retained: true }]
    })
  }
  const additions = draft.filters.filter((f) => f.id === null && !(f.createId !== null && current.has(f.createId)))
  return { ok: true, data: { draft: { ...draft, filters: [...listed, ...goneElsewhere, ...additions], listRevision: rig.filters.revision, listed: rig.filters.filters.map((f) => f.id), removed }, conflicts } }
}

export function RigFiltersDialog({ rig, gone, open, onOpenChange }: { rig: Rig; gone: boolean; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm<FiltersDraft>(open, () => draftOf(rig))
  const pending = useRef<Pending | null>(null)
  const label = m.settings_save()
  const fieldErrors = (draft: FilterDraft) => ({
    name: parseName(draft.name) ? undefined : m.settings_name_required(),
    bands: draft.bands.length > 0 ? undefined : m.equipment_pick_band(),
  })
  const errors: FieldErrors<string> = Object.fromEntries(values.filters.flatMap((draft) => Object.entries(fieldErrors(draft)).map(([field, message]) => [`${draft.key}-${field}`, message])))
  const edit = (key: string, patch: Partial<Pick<FilterDraft, FilterField>>) =>
    set({
      filters: values.filters.map((f) => (f.key === key ? { ...f, ...patch, edited: true, touched: [...new Set([...f.touched, ...FIELDS.filter((field) => field in patch)])] } : f)),
    })
  const remove = (draft: FilterDraft) => {
    // A filter a save that may have committed sent counts: its record may be on the rig.
    // Such a filter is removed with the id and fields that save sent, even one kept only for an edit (retained).
    const sent = pending.current?.sent.get(draft.key)
    const id = sent ? (sent.id ?? sent.createId ?? draft.createId) : draft.id
    const base = sent ? fieldsOf(sent) : draft.base
    set({
      filters: values.filters.filter((f) => f.key !== draft.key),
      removed: id !== null && base !== null && (sent !== undefined || !draft.retained) ? [...values.removed, { key: draft.key, id, base }] : values.removed,
    })
  }
  const add = () =>
    set({ filters: [...values.filters, { key: `new-${values.next}`, id: null, createId: crypto.randomUUID(), name: "", matchValues: "", bands: [], edited: false, touched: [], base: null, retained: false }], next: values.next + 1 })
  // The rig as read now, as a fresh draft: the only way on after a saved list whose reread failed.
  const reload = () =>
    settingsWrite(client, async (): Promise<ActionResult<null>> => {
      const read = await library.libraryListRigFilters()
      if (!read.ok) return read
      const now = read.data.find((r) => r.equipment.id === rig.equipment.id)
      if (now === undefined) return conflictOf("rigFiltersSave", rig.equipment.id, 0)
      pending.current = null
      set(draftOf(now))
      return { ok: true, data: null }
    })
  const locked = values.reload
  const unavailable = locked ? { action: m.actions_blocked({ action: label }), reason: m.refusal_blockers({ count: 1 }), blockers: [{ label: m.equipment_filters_reload_first() }] } : blockedByErrors(m, label, errors)
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.equipment_filters_title({ name: rig.equipment.name })}
      confirm={{
        id: "save-rig-filters",
        label,
        kind: "primary",
        unavailable,
        run: () =>
          settingsWrite(client, async () => {
            let draft = values
            for (;;) {
              // A save whose reply was lost is sent again exactly as it was
              // sent, with its submission id: if it committed, the library
              // answers its recorded result and writes nothing.
              let held: Pending
              if (pending.current !== null) held = pending.current
              else {
                const prepared = await saveFilters(rig.equipment.id, draft)
                if (!prepared.ok) {
                  // Nothing was sent. On a conflict (a removed filter edited since), take that edit as read: the removal stays for the next Save.
                  if (isConflict(prepared)) {
                    const again = await rebased(rig.equipment.id, draft)
                    if (again.ok) set(again.data.draft)
                  }
                  return prepared
                }
                held = { submissionId: crypto.randomUUID(), ...prepared.data, draft }
              }
              const result = await held.send(held.submissionId)
              if (mayHaveCommitted(result)) {
                pending.current = held
                return result
              }
              pending.current = null
              if (!result.ok && !isConflict(result)) return result
              // Settled: merge what was typed with the rig as read now, from
              // what was sent (a success) or last read (a conflict).
              const again = await rebased(rig.equipment.id, result.ok ? sentDraft(held, draft) : draft)
              if (!again.ok) {
                // After a conflict nothing was written: the draft stays and the next Save sends again.
                // After a success the rig is unknown here: lock until Reload.
                if (result.ok) set({ reload: true })
                return again
              }
              set(again.data.draft)
              if (!result.ok || !editedSince(held, draft, again.data.draft)) return result
              if (again.data.conflicts > 0) return conflictOf<Rig>("rigFiltersSave", rig.equipment.id, again.data.draft.listRevision)
              // Edits made since the save was sent, with no conflict: saved as a new submit.
              draft = again.data.draft
            }
          }),
      }}
    >
      {gone ? <DeletedElsewhere name={rig.equipment.name} /> : null}
      <Box
        title={m.equipment_filters()}
        count={values.filters.length}
        actions={
          locked ? (
            <ActionButton action={{ id: "reload-rig-filters", label: m.equipment_reload_filters(), icon: RotateCw, run: reload }} />
          ) : (
            <ActionButton action={{ id: "add-filter", label: m.equipment_add_filter(), icon: Plus, run: add }} />
          )
        }
      >
        {values.filters.length === 0
          ? m.tonight_no_filters()
          : values.filters.map((draft, index) => {
              const n = String(index + 1)
              const shown: FieldErrors<"name" | "bands"> = draft.edited ? fieldErrors(draft) : {}
              return (
                <FieldGroup
                  key={draft.key}
                  label={m.equipment_filter_numbered({ n })}
                  action={<IconButton label={m.equipment_remove_filter({ n })} icon={X} disabled={locked} onClick={() => remove(draft)} />}
                >
                  <TextField label={m.equipment_name()} value={draft.name} disabled={locked} onChange={(name) => edit(draft.key, { name })} error={shown.name} />
                  <TextField label={m.equipment_matches_filter()} placeholder={m.equipment_matches_example()} value={draft.matchValues} disabled={locked} onChange={(matchValues) => edit(draft.key, { matchValues })} />
                  <ChoiceListField<Band> label={m.equipment_bands()} value={draft.bands} options={BANDS.map((band) => ({ value: band, label: band }))} disabled={locked} onChange={(bands) => edit(draft.key, { bands })} error={shown.bands} />
                </FieldGroup>
              )
            })}
      </Box>
    </FormDialog>
  )
}
