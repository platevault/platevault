/**
 * A session's FILTER values that no filter on its confirmed rig matches
 * (PLAN-EQ-FR-04, PLAN-EQ-AC-03/04, D-W132): each shows as unknown with "Add
 * {value} to {rig}", the dialog Settings › Equipment uses. When a filter
 * record already matches the value, the prompt also offers that record.
 * Closing the dialog leaves the value unknown and the prompt in place. The
 * router hands this to the session page (`SessionIntakeProps.unknownFilters`).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type FilterRecord, library, libraryReads, type Rig } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import type { SessionUnknownFiltersProps } from "@/app/shell-contract"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { Notice } from "@/components/app/feedback"
import { filterRecordsQuery } from "./equipment-queries"
import { AddUnknownFilterDialog } from "./equipment-unknown-filters"
import { settingsWrite } from "./queries"

/** The record whose FILTER values include `value`, as the library compares them (it keys values, not the webview). */
function useMatchingRecord(value: string, records: readonly FilterRecord[] | undefined): FilterRecord | undefined {
  const lists = (records ?? []).map((r) => r.matchValues)
  const keyed = useQuery({
    queryKey: ["library", "session-filter-match", value, lists],
    queryFn: async () => {
      const kept = await libraryReads.libraryNormalizeFilterValues(lists)
      const withValue = await libraryReads.libraryNormalizeFilterValues(lists.map((list) => [value, ...list]))
      // An unreadable answer offers nothing; the Add prompt stays.
      if (!kept.ok || !withValue.ok) return lists.map(() => false)
      // Adding the value to a record's list drops it as a repeat only when the record already matches it.
      return kept.data.map((list, i) => list.length === (withValue.data[i]?.length ?? -1))
    },
    enabled: records !== undefined && records.length > 0,
  })
  const index = keyed.data?.findIndex(Boolean) ?? -1
  return index >= 0 ? records?.[index] : undefined
}

export function SessionUnknownFilters({ rigId, sessionId }: SessionUnknownFiltersProps) {
  const unknown = useQuery(libraryQuery("rigUnknownFilters", rigId))
  const rig = useQuery(libraryQuery("rigFiltersGet", rigId))
  const records = useQuery(filterRecordsQuery())
  const values = (unknown.data ?? []).flatMap((observed) => observed.values.filter((v) => v.sessionIds.includes(sessionId)))
  if (!rig.data || values.length === 0) return null
  return (
    <>
      {values.map((v) => (
        <UnknownValue key={v.value} rig={rig.data} value={v.value} records={records.data} />
      ))}
    </>
  )
}

function UnknownValue({ rig, value, records }: { rig: Rig; value: string; records: readonly FilterRecord[] | undefined }) {
  const m = useMessages()
  const client = useQueryClient()
  const [adding, setAdding] = useState(false)
  const record = useMatchingRecord(value, records)
  const addRecord = () =>
    settingsWrite(client, () =>
      library.rigFiltersSave(
        rig.equipment.id,
        [
          ...rig.filters.filters.map((f) => ({ id: f.id, createId: null, name: f.name, matchValues: f.matchValues, passbands: f.passbands, bands: f.bands })),
          ...(record ? [{ id: record.id, createId: null, name: record.name, matchValues: record.matchValues, passbands: record.passbands, bands: record.bands }] : []),
        ],
        rig.filters.revision,
        [],
        [],
        crypto.randomUUID(),
      ),
    )
  return (
    <>
      <Notice
        tone="warning"
        title={m.session_unknown_filter({ value })}
        actions={
          <>
            <ActionButton action={{ id: "add-unknown-filter", label: m.equipment_add_value_to_rig({ value, rig: rig.equipment.name }), kind: "primary", opensDialog: true, run: () => setAdding(true) }} />
            {record ? <ActionButton action={{ id: "use-filter-record", label: m.session_use_filter_record({ name: record.name }), run: addRecord }} /> : null}
          </>
        }
      />
      {adding ? <AddUnknownFilterDialog rig={rig} value={value} open onOpenChange={setAdding} /> : null}
    </>
  )
}
