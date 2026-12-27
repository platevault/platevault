/**
 * Settings › Equipment's record sections (PLAN-EQ-FR-01, PLAN-EQ-FR-06): the
 * telescopes, reducers and filter records, each its own list with Edit…,
 * Delete and Used by, and its own dialog. A save goes over the record's
 * revision with a submission id held until it settles (held-save.ts); a
 * refusal keeps the dialog and the draft. Delete removes a record no rig
 * selects; the library refuses one a rig version, a rig's filter list or a
 * Project group still names, and nothing changes.
 */
import { type UseQueryResult, useQueryClient } from "@tanstack/react-query"
import { Inbox } from "lucide-react"
import { useId } from "react"
import { type ActionResult, type FilterRecord, library, type Reducer, type Rig, STANDARD_FILTERS, type Telescope } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { EmptyState } from "@/components/app/feedback"
import { Section } from "@/components/app/page"
import { NumberField, TextField } from "@/components/app/fields"
import { fieldBlockers, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { UsedByPreview } from "@/components/app/previews"
import { ListSection } from "@/components/templates/settings-page"
import { formatList, numberText, orEmpty } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { draftOf, type PassbandsDraft, passbandSummary, resolvePassbands } from "@/lib/passbands"
import { useHeldSave } from "./held-save"
import { DeletedElsewhere, Read } from "./parts"
import { PassbandEditor } from "@/components/app/passband-editor"
import { settingsWrite } from "./queries"
import { formatValues, parseValues } from "./rig-filter-text"
import { rigLink } from "./rig-history"

/** The most characters a filter's name takes: the library refuses a longer one (`MAX_FILTER_NAME_CHARS`). */
export const FILTER_NAME_MAX = 24


const positive = (value: number | null) => value === null || (Number.isFinite(value) && value > 0)

/** The record a dialog saves over: its id (a new record's chosen id) and its revision (null to create). */
export interface RecordAt {
  id: string | null
  revision: number | null
}

/** Equal as the library saves them: text trimmed, lists item by item. */
export function sameValue<D>(field: keyof D, a: D, b: D): boolean {
  const x = a[field]
  const y = b[field]
  if (typeof x === "string" && typeof y === "string") return x.trim() === y.trim()
  if (Array.isArray(x) && Array.isArray(y)) return x.length === y.length && x.every((item, i) => item === y[i])
  // A draft part held as an object (the passband rows): equal when it reads the same.
  if (typeof x === "object" && x !== null && typeof y === "object" && y !== null) return JSON.stringify(x) === JSON.stringify(y)
  return x === y
}

/** "Used by 2 rigs ▸" with every rig linked; "–" for a record no rig selects. */
export function UsedBy({ rigs }: { rigs: readonly Rig[] | undefined }) {
  const m = useMessages()
  const users = rigs ?? []
  return <UsedByPreview label={m.equipment_used_by_rigs({ count: users.length })} items={users.map((rig) => ({ label: rig.equipment.name, link: rigLink(rig) }))} />
}

/** One record list: its rows, or an empty state that keeps the section's own Add…. */
export function RecordSection<T>({
  query,
  title,
  add,
  empty,
  columns,
  getRowId,
  rowLabel,
  rowActions,
  activeRowId,
}: {
  query: UseQueryResult<T[]>
  title: string
  add: Action
  empty: string
  columns: Column<T>[]
  getRowId: (row: T) => string
  rowLabel: (row: T) => string
  rowActions: (row: T) => MenuItem[]
  /** The row a link opened (`?rigId=`), marked current; null for none. */
  activeRowId?: string | null
}) {
  const id = useId()
  if (query.data === undefined) {
    // A failed or pending read stays in its own section, so the other sections still load (J15 S1).
    return (
      <Section level={3} id={id} title={title}>
        <Read query={query} label={title}>
          {() => null}
        </Read>
      </Section>
    )
  }
  return (
    <ListSection
      title={title}
      table={{ label: title, rows: query.data, columns, getRowId, rowLabel, rowActions, activeRowId, empty: <EmptyState icon={Inbox} title={empty} action={<ActionButton action={{ ...add, kind: "standard" }} />} /> }}
    />
  )
}

export function deleteItem(m: Messages, name: string, run: () => Promise<ActionResult<unknown>>): MenuItem[] {
  return [
    { separator: true },
    {
      id: "delete",
      label: m.settings_remove(),
      kind: "destructive",
      confirm: { title: m.settings_remove_title({ name }), confirm: { label: m.settings_remove(), kind: "destructive" } },
      run,
    },
  ]
}

interface DialogProps<T> {
  record: T | null
  gone: boolean
  open: boolean
  onOpenChange: (open: boolean) => void
}

// Telescopes

export function telescopeColumns(m: Messages, users: ReadonlyMap<string, Rig[]>): Column<Telescope>[] {
  return [
    { id: "name", header: m.equipment_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (t) => t.name, cell: (t) => t.name },
    { id: "focal", header: m.equipment_native_focal_length(), align: "right", sortValue: (t) => t.focalLengthMm, cell: (t) => orEmpty(t.focalLengthMm, numberText) },
    { id: "used", header: m.calibration_used_by(), sortValue: (t) => users.get(t.id)?.length ?? 0, cell: (t) => <UsedBy rigs={users.get(t.id)} /> },
  ]
}

interface TelescopeDraft {
  createId: string | null
  name: string
  focalLengthMm: number | null
}
const TELESCOPE_FIELDS = ["name", "focalLengthMm"] as const satisfies readonly (keyof TelescopeDraft)[]
const TELESCOPE_PATHS: FieldPaths<keyof TelescopeDraft> = { name: "name", focalLengthMm: "focalLengthMm" }

const telescopeDraftOf = (t: Telescope | null): TelescopeDraft => ({ createId: t ? null : crypto.randomUUID(), name: t?.name ?? "", focalLengthMm: t?.focalLengthMm ?? null })

export function TelescopeDialog({ record, gone, open, onOpenChange }: DialogProps<Telescope>) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<TelescopeDraft>(open, () => telescopeDraftOf(record))
  const held = useHeldSave<TelescopeDraft, RecordAt, Telescope>(() => ({ draft: values, at: { id: record?.id ?? values.createId, revision: record?.revision ?? null } }))
  const label = m.settings_save()
  const errors = { name: values.name.trim() ? undefined : m.settings_name_required(), focalLengthMm: positive(values.focalLengthMm) ? undefined : m.equipment_error_mm() }
  const save = () =>
    settingsWrite(client, () =>
      held(values, {
        command: "librarySaveTelescope",
        fields: TELESCOPE_FIELDS,
        same: sameValue,
        send: (draft, at) => {
          const input = { id: at.id, name: draft.name.trim(), focalLengthMm: draft.focalLengthMm }
          return (id) => library.librarySaveTelescope(input, at.revision, id)
        },
        read: async (at, reply) => {
          const id = reply?.id ?? at.id
          const read = await library.libraryListTelescopes()
          if (!read.ok) return read
          const saved = read.data.find((t) => t.id === id)
          return { ok: true, data: saved ? { draft: { ...telescopeDraftOf(saved), createId: null }, at: { id: saved.id, revision: saved.revision } } : null }
        },
        set,
      }),
    )
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={record ? m.settings_edit_title({ name: record.name }) : m.equipment_add_telescope()}
      confirm={{ id: "save-telescope", label, kind: "primary", run: () => refusing(save(), TELESCOPE_PATHS) }}
    >
      {gone && record ? <DeletedElsewhere name={record.name} /> : null}
      <TextField label={m.equipment_name()} value={values.name} onChange={(name) => set({ name })} field="name" error={shown(errors, "name")} autoFocus />
      <NumberField label={m.equipment_native_focal_length()} min={1} step={1} value={values.focalLengthMm} onChange={(focalLengthMm) => set({ focalLengthMm })} field="focalLengthMm" error={shown(errors, "focalLengthMm")} />
    </FormDialog>
  )
}

// Reducers

export function reducerColumns(m: Messages, users: ReadonlyMap<string, Rig[]>): Column<Reducer>[] {
  return [
    { id: "name", header: m.equipment_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (r) => r.name, cell: (r) => r.name },
    { id: "factor", header: m.equipment_factor(), align: "right", sortValue: (r) => r.factor, cell: (r) => `${numberText(r.factor)}×` },
    { id: "used", header: m.calibration_used_by(), sortValue: (r) => users.get(r.id)?.length ?? 0, cell: (r) => <UsedBy rigs={users.get(r.id)} /> },
  ]
}

interface ReducerDraft {
  createId: string | null
  name: string
  factor: number | null
}
const REDUCER_FIELDS = ["name", "factor"] as const satisfies readonly (keyof ReducerDraft)[]
const REDUCER_PATHS: FieldPaths<keyof ReducerDraft> = { name: "name", factor: "factor" }

const reducerDraftOf = (r: Reducer | null): ReducerDraft => ({ createId: r ? null : crypto.randomUUID(), name: r?.name ?? "", factor: r?.factor ?? null })

export function ReducerDialog({ record, gone, open, onOpenChange }: DialogProps<Reducer>) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<ReducerDraft>(open, () => reducerDraftOf(record))
  const held = useHeldSave<ReducerDraft, RecordAt, Reducer>(() => ({ draft: values, at: { id: record?.id ?? values.createId, revision: record?.revision ?? null } }))
  const label = m.settings_save()
  const factorOk = values.factor !== null && Number.isFinite(values.factor) && values.factor >= 0.2 && values.factor <= 3
  const errors = { name: values.name.trim() ? undefined : m.settings_name_required(), factor: factorOk ? undefined : m.equipment_error_reducer() }
  const save = () =>
    settingsWrite(client, () =>
      held(values, {
        command: "librarySaveReducer",
        fields: REDUCER_FIELDS,
        same: sameValue,
        send: (draft, at) => {
          const input = { id: at.id, name: draft.name.trim(), factor: draft.factor ?? 1 }
          return (id) => library.librarySaveReducer(input, at.revision, id)
        },
        read: async (at, reply) => {
          const id = reply?.id ?? at.id
          const read = await library.libraryListReducers()
          if (!read.ok) return read
          const saved = read.data.find((r) => r.id === id)
          return { ok: true, data: saved ? { draft: { ...reducerDraftOf(saved), createId: null }, at: { id: saved.id, revision: saved.revision } } : null }
        },
        set,
      }),
    )
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={record ? m.settings_edit_title({ name: record.name }) : m.equipment_add_reducer()}
      confirm={{ id: "save-reducer", label, kind: "primary", run: () => refusing(save(), REDUCER_PATHS) }}
    >
      {gone && record ? <DeletedElsewhere name={record.name} /> : null}
      <TextField label={m.equipment_name()} value={values.name} onChange={(name) => set({ name })} field="name" error={shown(errors, "name")} autoFocus />
      <NumberField label={m.equipment_reducer_field()} min={0.2} max={3} step={0.01} value={values.factor} onChange={(factor) => set({ factor })} field="factor" error={shown(errors, "factor")} />
    </FormDialog>
  )
}

// Filter records

export function filterColumns(m: Messages, users: ReadonlyMap<string, Rig[]>): Column<FilterRecord>[] {
  return [
    { id: "name", header: m.equipment_name(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: (f) => f.name, cell: (f) => f.name },
    { id: "matches", header: m.equipment_matches_filter(), truncate: true, sortValue: (f) => f.matchValues.join(","), cell: (f) => (f.matchValues.length > 0 ? formatList(f.matchValues) : "–") },
    { id: "passbands", header: m.equipment_passbands(), truncate: true, sortValue: (f) => f.passbands?.length ?? 0, cell: (f) => passbandSummary(m, f.passbands) || "–" },
    { id: "used", header: m.calibration_used_by(), sortValue: (f) => users.get(f.id)?.length ?? 0, cell: (f) => <UsedBy rigs={users.get(f.id)} /> },
  ]
}

interface FilterDraft {
  createId: string | null
  name: string
  /** As typed: FILTER values joined by `formatValues`. */
  matchValues: string
  passbands: PassbandsDraft
}
const FILTER_FIELDS = ["name", "matchValues", "passbands"] as const satisfies readonly (keyof FilterDraft)[]
const FILTER_PATHS: FieldPaths<keyof FilterDraft> = { name: "name", matchValues: "matchValues", passbands: "passbands" }

/** A new filter may start from a FILTER value the user is mapping: its name and matched value. */
const filterDraftOf = (f: FilterRecord | null, from?: string): FilterDraft => ({
  createId: f ? null : crypto.randomUUID(),
  name: f?.name ?? from?.slice(0, FILTER_NAME_MAX) ?? "",
  matchValues: f ? formatValues(f.matchValues) : from ? formatValues([from]) : "",
  passbands: draftOf(f?.passbands ?? []),
})

export function FilterDialog({ record, gone, open, onOpenChange, from }: DialogProps<FilterRecord> & { from?: string }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<FilterDraft>(open, () => filterDraftOf(record, from))
  const held = useHeldSave<FilterDraft, RecordAt, FilterRecord>(() => ({ draft: values, at: { id: record?.id ?? values.createId, revision: record?.revision ?? null } }))
  const label = m.settings_save()
  const resolved = resolvePassbands(values.passbands, m)
  const errors = { name: values.name.trim() ? undefined : m.settings_name_required(), passbands: resolved.errors[0] }
  const passbandsShown = shown(errors, "passbands")
  const save = () =>
    settingsWrite(client, () =>
      held(values, {
        command: "librarySaveFilter",
        fields: FILTER_FIELDS,
        same: sameValue,
        send: (draft, at) => {
          const input = { id: at.id, name: draft.name.trim(), matchValues: parseValues(draft.matchValues), passbands: resolvePassbands(draft.passbands, m).passbands, bands: [] }
          return (id) => library.librarySaveFilter(input, at.revision, id)
        },
        read: async (at, reply) => {
          const id = reply?.id ?? at.id
          const read = await library.libraryListFilters()
          if (!read.ok) return read
          const saved = read.data.find((f) => f.id === id)
          return { ok: true, data: saved ? { draft: { ...filterDraftOf(saved), createId: null }, at: { id: saved.id, revision: saved.revision } } : null }
        },
        set,
      }),
    )
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={record ? m.settings_edit_title({ name: record.name }) : m.equipment_add_filter()}
      confirm={{ id: "save-filter", label, kind: "primary", run: () => refusing(save(), FILTER_PATHS) }}
    >
      {gone && record ? <DeletedElsewhere name={record.name} /> : null}
      <TextField label={m.equipment_name()} value={values.name} onChange={(name) => set({ name })} maxLength={FILTER_NAME_MAX} field="name" error={shown(errors, "name")} autoFocus />
      <TextField label={m.equipment_matches_filter()} placeholder={m.equipment_matches_example()} value={values.matchValues} onChange={(matchValues) => set({ matchValues })} field="matchValues" error={shown(errors, "matchValues")} />
      <PassbandEditor
        draft={values.passbands}
        resolved={resolved}
        onChange={(passbands) => set({ passbands })}
        onStandard={(id) => {
          const standard = STANDARD_FILTERS.find((filter) => filter.id === id)
          if (standard) set({ name: standard.name.slice(0, FILTER_NAME_MAX) })
        }}
        error={passbandsShown ? (resolved.errors.length > 0 ? resolved.errors : [passbandsShown]) : undefined}
      />
    </FormDialog>
  )
}
