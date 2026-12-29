/**
 * Settings › Equipment, the configured filters (F-33, spec 072 PLAN-EQ-FR-04a):
 *
 * - Built-in filters (L, R, G, B, Ha, SII, OIII) list the aliases they ship
 *   with, which stay, and the user's own. Add alias adds one; Edit alias and
 *   Remove alias change the user's own; Reset aliases clears them
 *   (`library_*_built_in_alias*`). A filter of the user's own is a filter
 *   record, with its FILTER values as its aliases, in the Filters list.
 * - Unmapped FILTER values are the header strings no configured filter
 *   claims. They are not filters: each has Map to a filter (an alias of a
 *   built-in or a record) and Create filter (`library_unmapped_filter_values`).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type BuiltInFilter, library, type RigFilterValue } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Column, MenuItem } from "@/components/app/contracts"
import { SelectField, TextField } from "@/components/app/fields"
import { fieldBlockers, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { ListSection } from "@/components/templates/settings-page"
import { formatCount, formatList } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { builtInFiltersQuery, filterRecordsQuery, unmappedFilterValuesQuery } from "./equipment-queries"
import { FILTER_NAME_MAX, FilterDialog } from "./equipment-sections"
import { settingsWrite } from "./queries"

/** What the alias dialog is for: a new alias of `filter`, or `replacing` swapped for the typed one. */
type AliasEditing = { filter: string; replacing: string | null } | null

function builtInColumns(m: Messages): Column<BuiltInFilter>[] {
  return [
    { id: "name", header: m.equipment_name(), rowHeader: true, sortValue: (f) => f.name, cell: (f) => f.name },
    { id: "seeded", header: m.filterconf_built_in_aliases(), truncate: true, sortValue: (f) => f.seededAliases.length, cell: (f) => formatList(f.seededAliases) },
    { id: "own", header: m.filterconf_own_aliases(), truncate: true, sortValue: (f) => f.userAliases.length, cell: (f) => (f.userAliases.length > 0 ? formatList(f.userAliases) : "–") },
  ]
}

export function BuiltInFilters() {
  const m = useMessages()
  const client = useQueryClient()
  const built = useQuery(builtInFiltersQuery())
  const [editing, setEditing] = useState<AliasEditing>(null)
  if (built.data === undefined) return null
  const rowActions = (f: BuiltInFilter): MenuItem[] => {
    const own = f.userAliases.flatMap((alias): MenuItem[] => [
      { id: "edit-alias", label: m.filterconf_edit_alias({ alias }), opensDialog: true, run: () => setEditing({ filter: f.name, replacing: alias }) },
      {
        id: "remove-alias",
        label: m.filterconf_remove_alias({ alias }),
        kind: "destructive",
        confirm: { title: m.filterconf_remove_alias_title({ alias }), confirm: { label: m.filterconf_remove_alias({ alias }), kind: "destructive" } },
        run: () => settingsWrite(client, () => library.libraryRemoveBuiltInAlias(f.name, alias)),
      },
    ])
    const reset: MenuItem[] =
      f.userAliases.length > 0
        ? [
            { separator: true },
            {
              id: "reset-aliases",
              label: m.filterconf_reset_aliases(),
              kind: "destructive",
              confirm: { title: m.filterconf_reset_aliases_title({ filter: f.name }), summary: m.filterconf_reset_aliases_change({ filter: f.name }), confirm: { label: m.filterconf_reset_aliases(), kind: "destructive" } },
              run: () => settingsWrite(client, () => library.libraryResetBuiltInAliases(f.name)),
            },
          ]
        : []
    return [{ id: "add-alias", label: m.filterconf_add_alias(), opensDialog: true, run: () => setEditing({ filter: f.name, replacing: null }) }, ...own, ...reset]
  }
  return (
    <>
      <ListSection title={m.filterconf_built_in_title()} table={{ label: m.filterconf_built_in_title(), rows: built.data, columns: builtInColumns(m), getRowId: (f) => f.name, rowLabel: (f) => f.name, rowActions }} />
      {editing ? <AliasDialog editing={editing} open onOpenChange={(open) => !open && setEditing(null)} /> : null}
    </>
  )
}

/** One alias of a built-in filter, typed and saved: a new one, or a replacement of one of the user's own. */
function AliasDialog({ editing, open, onOpenChange }: { editing: NonNullable<AliasEditing>; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<{ alias: string }>(open, () => ({ alias: editing.replacing ?? "" }))
  const label = m.settings_save()
  const errors = { alias: values.alias.trim() ? undefined : m.filterconf_alias_required() }
  // A replacement adds the new alias first, so a refusal leaves the old one in place.
  const save = () =>
    settingsWrite(client, async () => {
      // Saving the alias unchanged writes nothing: removing the empty alias is a no-op that still answers.
      if (editing.replacing !== null && editing.replacing.trim() === values.alias.trim()) return library.libraryRemoveBuiltInAlias(editing.filter, "")
      const added = await library.libraryAddBuiltInAlias(editing.filter, values.alias)
      if (!added.ok || editing.replacing === null) return added
      return library.libraryRemoveBuiltInAlias(editing.filter, editing.replacing)
    })
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={editing.replacing === null ? m.filterconf_add_alias_title({ filter: editing.filter }) : m.filterconf_edit_alias_title({ alias: editing.replacing })}
      confirm={{ id: "save-alias", label, kind: "primary", run: () => refusing(save(), { alias: "alias" }) }}
    >
      <TextField label={m.filterconf_alias_field()} value={values.alias} onChange={(alias) => set({ alias })} maxLength={FILTER_NAME_MAX} error={shown(errors, "alias")} autoFocus field="alias" />
    </FormDialog>
  )
}

/** A target of "Map to a filter": a built-in by name, or a record by id. */
const BUILT_IN = "built-in:"
const RECORD = "record:"

export function UnmappedFilterValues() {
  const m = useMessages()
  const unmapped = useQuery(unmappedFilterValuesQuery())
  const [mapping, setMapping] = useState<string | null>(null)
  const [creating, setCreating] = useState<string | null>(null)
  // With every value mapped there is nothing to act on, so the section is not shown.
  if (unmapped.data === undefined || unmapped.data.length === 0) return null
  const columns: Column<RigFilterValue>[] = [
    { id: "value", header: m.equipment_filter_value(), rowHeader: true, truncate: true, sortValue: (v) => v.value, cell: (v) => v.value },
    { id: "state", header: m.filterconf_unmapped_state(), cell: () => m.filterconf_unmapped_state(), static: true },
    { id: "sessions", header: m.filterconf_unmapped_sessions(), align: "right", sortValue: (v) => v.sessionIds.length, cell: (v) => formatCount(v.sessionIds.length) },
  ]
  const rowActions = (v: RigFilterValue): MenuItem[] => [
    { id: "map-value", label: m.filterconf_unmapped_map(), opensDialog: true, run: () => setMapping(v.value) },
    { id: "create-filter", label: m.filterconf_unmapped_create(), opensDialog: true, run: () => setCreating(v.value) },
  ]
  return (
    <>
      <ListSection
        title={m.filterconf_unmapped_title()}
        table={{ label: m.filterconf_unmapped_title(), rows: unmapped.data, columns, getRowId: (v) => v.value, rowLabel: (v) => v.value, rowActions }}
      />
      {mapping !== null ? <MapDialog value={mapping} open onOpenChange={(open) => !open && setMapping(null)} /> : null}
      {creating !== null ? <FilterDialog record={null} gone={false} from={creating} open onOpenChange={(open) => !open && setCreating(null)} /> : null}
    </>
  )
}

/** Adds the value as an alias of the chosen filter: a built-in's own alias, or one more FILTER value of a filter record. */
function MapDialog({ value, open, onOpenChange }: { value: string; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const built = useQuery(builtInFiltersQuery())
  const records = useQuery(filterRecordsQuery())
  const options = [...(built.data ?? []).map((f) => ({ value: `${BUILT_IN}${f.name}`, label: f.name })), ...(records.data ?? []).map((f) => ({ value: `${RECORD}${f.id}`, label: f.name }))]
  const { values, set, shown, refusing } = useDialogForm<{ target: string }>(open, () => ({ target: "" }))
  const label = m.settings_save()
  const errors = { target: values.target ? undefined : m.filterconf_unmapped_target() }
  const save = () =>
    settingsWrite(client, () => {
      if (values.target.startsWith(BUILT_IN)) return library.libraryAddBuiltInAlias(values.target.slice(BUILT_IN.length), value)
      const id = values.target.slice(RECORD.length)
      const record = records.data?.find((f) => f.id === id)
      // A record deleted since the list was read is saved at revision 0, which the library answers with a conflict.
      if (!record) return library.librarySaveFilter({ id, name: value, matchValues: [value], passbands: [{ centreNm: 550, fwhmNm: 300 }] }, 0, crypto.randomUUID())
      const input = { id: record.id, name: record.name, matchValues: [...record.matchValues, value], passbands: record.passbands }
      return library.librarySaveFilter(input, record.revision, crypto.randomUUID())
    })
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={m.filterconf_unmapped_map_title({ value })}
      confirm={{ id: "save-mapping", label, kind: "primary", run: () => refusing(save(), { target: "target" }) }}
    >
      <SelectField label={m.filterconf_unmapped_target()} value={values.target} options={options} onChange={(target) => set({ target })} error={shown(errors, "target")} field="target" />
    </FormDialog>
  )
}
