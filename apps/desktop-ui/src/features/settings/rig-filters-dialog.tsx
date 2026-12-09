/**
 * Settings › Equipment › Edit filters… (PLAN-EQ-FR-01, PLAN-EQ-FR-02): a
 * rig's filter list, saved whole over the list's revision
 * (`rig_filters_save`). Each filter has a name, the FITS FILTER values it
 * matches (comma-separated) and the bands it passes, at least one.
 *
 * A filter is a record other rigs may select too. The list save selects
 * records by id and keeps their saved fields, so a listed filter's edit goes
 * with the list save as an edit of its record, holding only the fields the
 * user changed from the snapshot the dialog opened with, at the revision the
 * record had while those fields still read as opened. The library saves the
 * edits and the list in one transaction: a field edited elsewhere since is a
 * conflict, never overwritten, and any refusal saves no record and no rig's
 * list. A field the user did not change is never sent, so an edit made
 * elsewhere to it stays. After a conflict the snapshot takes the record as
 * read again, so Save then saves the user's changes over it. A filter added
 * here is created by the list save.
 *
 * The dialog reads the rig from the current read on every render, so a Save
 * after `conflict` names the revision read again and the user's edits stay;
 * any refusal keeps the dialog and the draft (PLAN-EQ-FR-06). The library
 * checks the rest, such as a FILTER value two filters both match, and its
 * refusal shows in the dialog.
 */
import { useQueryClient } from "@tanstack/react-query"
import { Plus, X } from "lucide-react"
import { type ActionResult, type Band, type FilterRecord, library, type Rig, type RigFilterEditInput, type RigFilterInput } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton, IconButton } from "@/components/app/actions"
import { Box } from "@/components/app/box"
import { ChoiceListField, FieldGroup, TextField } from "@/components/app/fields"
import { blockedByErrors, type FieldErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { isConflict, settingsWrite } from "./queries"

/** Every band, in `Band` order: the order the library keeps a filter's bands in. */
const BANDS: readonly Band[] = ["L", "R", "G", "B", "Ha", "SII", "OIII"]

interface FilterDraft {
  /** Stable while the dialog is open: the filter's id, or `new-{n}` for one added here. */
  key: string
  id: string | null
  name: string
  /** As typed: comma-separated FILTER values. */
  matchValues: string
  bands: Band[]
  /** False for a filter just added and not yet changed, so it opens without messages. */
  edited: boolean
}

interface FiltersDraft {
  filters: FilterDraft[]
  /** The next `new-{n}` key. */
  next: number
  /** Each listed filter's fields as the dialog opened, by id; changes are measured from these. */
  opened: Record<string, Omit<RigFilterInput, "id">>
}

function draftOf(rig: Rig): FiltersDraft {
  return {
    filters: rig.filters.filters.map((f) => ({ key: f.id, id: f.id, name: f.name, matchValues: f.matchValues.join(", "), bands: [...f.bands], edited: true })),
    next: 1,
    opened: Object.fromEntries(rig.filters.filters.map((f) => [f.id, { name: f.name, matchValues: [...f.matchValues], bands: [...f.bands] }])),
  }
}

function inputOf(draft: FilterDraft): RigFilterInput {
  return {
    id: draft.id,
    name: draft.name.trim(),
    matchValues: draft.matchValues
      .split(",")
      .map((value) => value.trim())
      .filter(Boolean),
    bands: draft.bands,
  }
}

type FilterField = "name" | "matchValues" | "bands"
const FIELDS: readonly FilterField[] = ["name", "matchValues", "bands"]

function sameField(a: Omit<RigFilterInput, "id">, b: Omit<RigFilterInput, "id">, field: FilterField): boolean {
  return field === "name" ? a.name === b.name : a[field].join("\n") === b[field].join("\n")
}

/** The fields of a listed filter the user changed from how the dialog opened. */
function changedFields(input: RigFilterInput, opened: Omit<RigFilterInput, "id"> | undefined): FilterField[] {
  return opened === undefined ? [] : FIELDS.filter((field) => !sameField(input, opened, field))
}

/**
 * Save the list with an edit of each listed filter the user changed, holding
 * only the changed fields. The revision passed is the record's while those
 * fields read as opened; once one differs, 0 (no saved record's revision)
 * makes the library answer `conflict`. `records` is the read used, to rebase
 * the snapshot after a conflict.
 */
async function saveFilters(rig: Rig, draft: FiltersDraft): Promise<{ result: ActionResult<Rig>; records?: FilterRecord[] }> {
  const inputs = draft.filters.map(inputOf)
  const changed = inputs.flatMap((input) => {
    const fields = input.id === null ? [] : changedFields(input, draft.opened[input.id])
    return fields.length > 0 && input.id !== null ? [{ input, id: input.id, fields }] : []
  })
  let edits: RigFilterEditInput[] = []
  let records: FilterRecord[] | undefined
  if (changed.length > 0) {
    const read = await library.libraryListFilters()
    if (!read.ok) return { result: read }
    records = read.data
    edits = changed.map(({ input, id, fields }) => {
      const record = read.data.find((r) => r.id === id)
      const opened = draft.opened[id]
      const unchanged = record !== undefined && opened !== undefined && fields.every((field) => sameField(record, opened, field))
      return {
        id,
        revision: unchanged ? record.revision : 0,
        name: fields.includes("name") ? input.name : null,
        matchValues: fields.includes("matchValues") ? input.matchValues : null,
        bands: fields.includes("bands") ? input.bands : null,
      }
    })
  }
  return { result: await library.rigFiltersSave(rig.equipment.id, inputs, rig.filters.revision, edits), records }
}

export function RigFiltersDialog({ rig, open, onOpenChange }: { rig: Rig; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm<FiltersDraft>(open, () => draftOf(rig))
  const label = m.settings_save()
  const fieldErrors = (draft: FilterDraft) => ({
    name: draft.name.trim() ? undefined : m.settings_name_required(),
    bands: draft.bands.length > 0 ? undefined : m.equipment_pick_band(),
  })
  const errors: FieldErrors<string> = Object.fromEntries(values.filters.flatMap((draft) => Object.entries(fieldErrors(draft)).map(([field, message]) => [`${draft.key}-${field}`, message])))
  const edit = (key: string, patch: Partial<FilterDraft>) => set({ filters: values.filters.map((f) => (f.key === key ? { ...f, ...patch, edited: true } : f)) })
  const add = () => set({ filters: [...values.filters, { key: `new-${values.next}`, id: null, name: "", matchValues: "", bands: [], edited: false }], next: values.next + 1 })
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
            const { result, records } = await saveFilters(rig, values)
            // After a conflict, measure changes from the records as read again.
            if (!result.ok && isConflict(result) && records !== undefined) {
              set({ opened: { ...values.opened, ...Object.fromEntries(records.map((r) => [r.id, { name: r.name, matchValues: r.matchValues, bands: r.bands }])) } })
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
                  <TextField label={m.equipment_matches_filter()} description={m.equipment_comma_separated()} value={draft.matchValues} onChange={(matchValues) => edit(draft.key, { matchValues })} />
                  <ChoiceListField<Band> label={m.equipment_bands()} value={draft.bands} options={BANDS.map((band) => ({ value: band, label: band }))} onChange={(bands) => edit(draft.key, { bands })} error={shown.bands} />
                </FieldGroup>
              )
            })}
      </Box>
    </FormDialog>
  )
}
