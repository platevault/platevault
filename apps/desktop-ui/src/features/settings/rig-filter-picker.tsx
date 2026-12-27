/**
 * Settings › Equipment, a rig's Edit filters…: which filter records the rig
 * selects (PLAN-EQ-FR-01). Each pick is sent by id over `rig_filters_save`,
 * so the record keeps its saved name, FILTER values and bands; a filter's own
 * fields are edited only on the filter record. A record taken off is named as
 * removed at the record revision read with the list, never the page's later
 * one. Each record merges on its own after a conflict (held-save.ts), so a
 * filter another writer added, created or took off stays as they left it
 * unless the user changed that one too. A picked record deleted elsewhere
 * blocks Save until the user clears it.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useRef, useState } from "react"
import { type FilterRecord, library, type Rig, type RigFilter } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ChoiceListField } from "@/components/app/fields"
import { fieldBlockers, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { formatList } from "@/lib/format"
import { conflictOf, useHeldSave } from "./held-save"
import { DeletedElsewhere } from "./parts"
import { settingsWrite } from "./queries"

/** Whether the rig selects each filter record, by record id. */
type FilterPick = Record<string, boolean>

/** The rig's filter list and the filter records, read together: the list's revision, what it selects, and each record with its revision. */
interface ListAt {
  id: string
  revision: number
  listed: readonly RigFilter[]
  records: readonly FilterRecord[]
}

/** Every id the read knows: records in their order, then filters the rig lists with no record. */
function pickIds(at: Pick<ListAt, "listed" | "records">): string[] {
  const ids = at.records.map((r) => r.id)
  return [...ids, ...at.listed.map((f) => f.id).filter((id) => !ids.includes(id))]
}

function pickOf(rig: Rig, records: readonly FilterRecord[]): { draft: FilterPick; at: ListAt } {
  const at = { id: rig.equipment.id, revision: rig.filters.revision, listed: rig.filters.filters, records }
  return { draft: Object.fromEntries(pickIds(at).map((id) => [id, at.listed.some((f) => f.id === id)])), at }
}

export function RigFilterPicker({ rig, gone, open, onOpenChange, records }: { rig: Rig; gone: boolean; open: boolean; onOpenChange: (open: boolean) => void; records: readonly FilterRecord[] }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, refusing } = useDialogForm<FilterPick>(open, () => pickOf(rig, records).draft)
  const held = useHeldSave<FilterPick, ListAt, Rig>(() => pickOf(rig, records))
  // The list and records as this dialog last read them; a read after a save or a conflict replaces it, page refreshes never do.
  const [seen, setSeen] = useState<ListAt>(() => pickOf(rig, records).at)
  // Every name this dialog has shown, so a record deleted since keeps its label.
  const names = useRef(new Map<string, string>())
  for (const f of [...seen.listed, ...seen.records]) names.current.set(f.id, f.name)
  const ids = [...new Set([...pickIds(seen), ...Object.keys(values)])]
  const known = (id: string) => seen.records.some((r) => r.id === id) || seen.listed.some((f) => f.id === id)
  const goneIds = ids.filter((id) => values[id] && !known(id))
  const error = goneIds.length > 0 ? m.equipment_error_filter_gone({ names: formatList(goneIds.map((id) => names.current.get(id) ?? id)) }) : undefined
  const label = m.settings_save()
  const save = () => {
    // Records a read names that this Save had not seen join the merge, so a filter another writer created is never dropped.
    const fields = [...ids]
    // Once this Save has read the list again, it sends nothing more: the user sees the merge and saves it themselves.
    let reread: ReturnType<typeof pickOf> | null = null
    return settingsWrite(client, () =>
      held(values, {
        command: "rigFiltersSave",
        fields,
        same: (field, a, b) => (a[field] ?? false) === (b[field] ?? false),
        send: (draft, at) => {
          if (reread) return () => Promise.resolve(conflictOf<Rig>("rigFiltersSave", null, null))
          const filters = pickIds(at).flatMap((id) => {
            const record = at.records.find((r) => r.id === id) ?? at.listed.find((f) => f.id === id)
            return draft[id] && record ? [{ id, createId: null, name: record.name, matchValues: record.matchValues, passbands: record.passbands, bands: record.bands }] : []
          })
          // A listed filter with no record was deleted: revision 0, which the library answers with a conflict.
          const removed = at.listed.filter((f) => !draft[f.id]).map((f) => ({ id: f.id, revision: at.records.find((r) => r.id === f.id)?.revision ?? 0 }))
          return (submissionId) => library.rigFiltersSave(at.id, filters, at.revision, [], removed, submissionId)
        },
        read: async (at) => {
          // That stop is answered from the read just made, with no second read to fail.
          if (reread) return { ok: true, data: reread }
          const [lists, recordsNow] = await Promise.all([library.libraryListRigFilters(), library.libraryListFilters()])
          if (!lists.ok) return lists
          if (!recordsNow.ok) return recordsNow
          const now = lists.data.find((r) => r.equipment.id === at.id)
          if (!now) return { ok: true, data: null }
          const fresh = pickOf(now, recordsNow.data)
          for (const id of pickIds(fresh.at)) if (!fields.includes(id)) fields.push(id)
          setSeen(fresh.at)
          reread = fresh
          return { ok: true, data: fresh }
        },
        set,
      }),
    )
  }
  return (
    <FormDialog
      blockers={fieldBlockers({ filters: error })}
      open={open}
      onOpenChange={onOpenChange}
      title={m.equipment_filters_title({ name: rig.equipment.name })}
      confirm={{ id: "save-rig-filters", label, kind: "primary", run: () => refusing(save(), {}) }}
    >
      {gone ? <DeletedElsewhere name={rig.equipment.name} /> : null}
      <ChoiceListField<string>
        label={m.equipment_filters()}
        value={ids.filter((id) => values[id])}
        options={ids.map((id) => ({ value: id, label: names.current.get(id) ?? id }))}
        empty={m.tonight_no_filters()}
        field="filters"
        error={error}
        onChange={(picked) => set(Object.fromEntries(ids.map((id) => [id, picked.includes(id)])))}
      />
    </FormDialog>
  )
}
