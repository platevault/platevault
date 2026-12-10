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
 * refusal keeps the dialog and the draft (PLAN-EQ-FR-06). The library checks
 * the rest, such as a FILTER value two filters both match, and its refusal
 * shows in the dialog.
 */
import { useQueryClient } from "@tanstack/react-query"
import { Plus, X } from "lucide-react"
import { type ActionResult, type Band, library, type Rig, type RigFilter, type RigFilterEditInput, type RigFilterInput } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton, IconButton } from "@/components/app/actions"
import { Box } from "@/components/app/box"
import { ChoiceListField, FieldGroup, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { isConflict, settingsWrite } from "./queries"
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
}

function fieldsOf(f: FilterFields): FilterFields {
  return { name: f.name, matchValues: [...f.matchValues], bands: [...f.bands] }
}

function filterDraftOf(f: RigFilter): FilterDraft {
  return { key: f.id, id: f.id, createId: null, name: formatName(f.name), matchValues: formatValues(f.matchValues), bands: [...f.bands], edited: true, touched: [], base: fieldsOf(f), retained: false }
}

function draftOf(rig: Rig): FiltersDraft {
  return { filters: rig.filters.filters.map(filterDraftOf), next: 1, listRevision: rig.filters.revision, listed: rig.filters.filters.map((f) => f.id) }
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

/**
 * Save the list, at the revision the dialog read it at, with an edit of each
 * listed filter the user changed, holding only the changed fields. The
 * revision passed is the record's while those fields read as last read; once
 * one differs, 0 (no saved record's revision) makes the library answer
 * `conflict`.
 */
async function saveFilters(equipmentId: string, draft: FiltersDraft): Promise<ActionResult<Rig>> {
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
  return library.rigFiltersSave(equipmentId, filters.map(inputFor), draft.listRevision, edits)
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
async function rebased(equipmentId: string, draft: FiltersDraft): Promise<FiltersDraft | undefined> {
  const read = await library.libraryListRigFilters()
  const rig = read.ok ? read.data.find((r) => r.equipment.id === equipmentId) : undefined
  if (rig === undefined) return undefined
  const writer = await writerValues(draft.filters)
  if (!writer.ok) return undefined
  const current = new Map(rig.filters.filters.map((f) => [f.id, f]))
  const merged = (f: FilterDraft, record: FilterFields | undefined): FilterDraft => {
    const input = inputOf(f, writer.data)
    const touched = f.base === null ? f.touched : f.touched.filter((field) => !sameField(input, f.base as FilterFields, field))
    if (record === undefined) return { ...f, touched }
    const mine = (field: FilterField) => touched.includes(field)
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
  const listed = rig.filters.filters.flatMap((record) => {
    const mine = byId.get(record.id)
    if (mine !== undefined) return [{ ...merged(mine, record), retained: false }]
    const created = ownCreated.get(record.id)
    if (created !== undefined) return [{ ...merged({ ...created, id: record.id, createId: null }, record), retained: false }]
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
    if (!records.ok) return undefined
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
  return { ...draft, filters: [...listed, ...goneElsewhere, ...additions], listRevision: rig.filters.revision, listed: rig.filters.filters.map((f) => f.id) }
}

export function RigFiltersDialog({ rig, open, onOpenChange }: { rig: Rig; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm<FiltersDraft>(open, () => draftOf(rig))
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
  const add = () =>
    set({ filters: [...values.filters, { key: `new-${values.next}`, id: null, createId: crypto.randomUUID(), name: "", matchValues: "", bands: [], edited: false, touched: [], base: null, retained: false }], next: values.next + 1 })
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.equipment_filters_title({ name: rig.equipment.name })}
      confirm={{
        id: "save-rig-filters",
        label,
        kind: "primary",
        unavailable: blockedByErrors(m, label, errors),
        run: () =>
          settingsWrite(client, async () => {
            const result = await saveFilters(rig.equipment.id, values)
            if (isConflict(result)) {
              const again = await rebased(rig.equipment.id, values)
              if (again !== undefined) set(again)
            }
            return result
          }),
      }}
    >
      <Box title={m.equipment_filters()} count={values.filters.length} actions={<ActionButton action={{ id: "add-filter", label: m.equipment_add_filter(), icon: Plus, run: add }} />}>
        {values.filters.length === 0
          ? m.tonight_no_filters()
          : values.filters.map((draft, index) => {
              const n = String(index + 1)
              const shown: FieldErrors<"name" | "bands"> = draft.edited ? fieldErrors(draft) : {}
              return (
                <FieldGroup
                  key={draft.key}
                  label={m.equipment_filter_numbered({ n })}
                  action={<IconButton label={m.equipment_remove_filter({ n })} icon={X} onClick={() => set({ filters: values.filters.filter((f) => f.key !== draft.key) })} />}
                >
                  <TextField label={m.equipment_name()} value={draft.name} onChange={(name) => edit(draft.key, { name })} error={shown.name} />
                  <TextField label={m.equipment_matches_filter()} placeholder={m.equipment_matches_example()} value={draft.matchValues} onChange={(matchValues) => edit(draft.key, { matchValues })} />
                  <ChoiceListField<Band> label={m.equipment_bands()} value={draft.bands} options={BANDS.map((band) => ({ value: band, label: band }))} onChange={(bands) => edit(draft.key, { bands })} error={shown.bands} />
                </FieldGroup>
              )
            })}
      </Box>
    </FormDialog>
  )
}
