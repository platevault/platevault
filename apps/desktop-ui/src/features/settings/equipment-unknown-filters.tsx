/**
 * Settings › Equipment, unknown FILTER values (J15 S4c/S4d, PLAN-EQ-FR-04,
 * PLAN-EQ-AC-03/04): each FILTER value on a rig's confirmed sessions that
 * none of its filters match (`rig_unknown_filters`).
 *
 * - A shown value is a notice on its rig with Add filter and Not now.
 * - Not now hides it (`rig_filter_set_hidden`); the rig's Hidden line lists
 *   it, and Show brings every hidden value of that rig back. Neither changes
 *   a filter list, and the value stays unknown on its sessions.
 * - Add filter opens "Add {value}": the name is the value, the bands start
 *   from a guess the user confirms, and Save appends it to the rig's list
 *   over the list's revision (`rig_filters_save`).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useRef, useState } from "react"
import { type ActionResult, type Band, library, type Rig, type RigFilterInput, type RigHiddenFilter } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { ActionError, Notice } from "@/components/app/feedback"
import { ChoiceListField, TextField } from "@/components/app/fields"
import { blockedByErrors, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { reversible } from "@/components/app/reversible"
import { formatCount, formatList } from "@/lib/format"
import { readError } from "./parts"
import { invalidateSettingsReads, mayHaveCommitted, settingsWrite } from "./queries"

/** Every band, in `Band` order. */
const BANDS: readonly Band[] = ["L", "R", "G", "B", "Ha", "SII", "OIII"]

/** Bands a FILTER value most likely passes, to start "Add {value}". The user confirms them. */
export function guessBands(value: string): Band[] {
  const v = value.toLowerCase()
  const found = new Set<Band>()
  if (/h-?a|halpha|h-alpha/.test(v)) found.add("Ha")
  if (/o-?iii|o3/.test(v)) found.add("OIII")
  if (/s-?ii|s2/.test(v)) found.add("SII")
  if (/extreme|enhance|dual|duo/.test(v)) {
    found.add("Ha")
    found.add("OIII")
  }
  if (found.size === 0) {
    if (/^l$|lum/.test(v)) found.add("L")
    else if (/^r$|red/.test(v)) found.add("R")
    else if (/^g$|green/.test(v)) found.add("G")
    else if (/^b$|blue/.test(v)) found.add("B")
  }
  return BANDS.filter((band) => found.has(band))
}

export function UnknownFilters({ rigs }: { rigs: Rig[] }) {
  const m = useMessages()
  const client = useQueryClient()
  const unknown = useQuery(libraryQuery("rigUnknownFilters", null))
  const hidden = useQuery(libraryQuery("rigHiddenFilters"))
  const [adding, setAdding] = useState<{ rig: string; value: string } | null>(null)
  const failed = unknown.isError ? unknown : hidden.isError ? hidden : null
  if (failed) {
    return (
      <ActionError
        message={readError(m, failed.error)}
        onRetry={() => {
          if (unknown.isError) void unknown.refetch()
          if (hidden.isError) void hidden.refetch()
        }}
      />
    )
  }
  // Offer no Add filter or Not now for a value until both reads resolve: a hidden value must not show first.
  if (!unknown.data || !hidden.data) return null
  const hiddenRows: RigHiddenFilter[] = hidden.data
  const isHidden = (rig: string, value: string) => hiddenRows.some((h) => h.equipmentId === rig && h.value === value)
  // One transaction for the batch; `strict` (an Undo) refuses it whole when any value is no longer in the state the action left.
  const setMany = (rig: string, values: string[], on: boolean, strict: boolean) => settingsWrite(client, () => library.rigFiltersSetHidden(rig, values, on, strict))
  // The rig's hidden values as the library holds them now: the state Not now and Show change.
  const hiddenOf = (rig: string) => async (): Promise<ActionResult<string[]>> => {
    const rows = await library.rigHiddenFilters()
    return rows.ok ? { ok: true, data: rows.data.filter((h) => h.equipmentId === rig).map((h) => h.value).sort() } : rows
  }
  // Undo puts back exactly the values the write reported it changed, in one strict batch: it refuses whole if any is no longer in the state the write left.
  const sortedWith = (list: string[], values: string[]) => [...new Set([...list, ...values])].sort()
  const sortedWithout = (list: string[], values: string[]) => list.filter((value) => !values.includes(value))
  const rigOf = (id: string) => rigs.find((r) => r.equipment.id === id)
  const addingRig = adding ? rigOf(adding.rig) : undefined
  return (
    <>
      {unknown.data.map((observed) => {
        const shown = observed.values.filter((v) => !isHidden(observed.equipmentId, v.value))
        const set = observed.values.filter((v) => isHidden(observed.equipmentId, v.value))
        return (
          <Section key={observed.equipmentId} level={3} id={`unknown-${observed.equipmentId}`} title={observed.rigName}>
            {shown.map((v) => (
              <Notice
                key={v.value}
                tone="warning"
                title={m.equipment_unknown_filter({ value: v.value, count: v.sessionIds.length, n: formatCount(v.sessionIds.length) })}
                actions={
                  <>
                    <ActionButton action={{ id: "add-unknown-filter", label: m.equipment_add_filter(), kind: "primary", opensDialog: true, run: () => setAdding({ rig: observed.equipmentId, value: v.value }) }} />
                    <ActionButton
                      action={reversible({ id: "hide-unknown-filter", label: m.equipment_not_now() }, () => setMany(observed.equipmentId, [v.value], true, false), {
                        message: m.equipment_hidden_notice({ value: v.value }),
                        command: "rigFiltersSetHidden",
                        // A Not now that changed nothing (another window hid it first) is not this action's to undo.
                        changed: (values) => values.length > 0,
                        read: hiddenOf(observed.equipmentId),
                        after: (changed, hiddenBefore) => sortedWith(hiddenBefore, changed),
                        restore: (_before, _after, changed) => setMany(observed.equipmentId, changed, false, true),
                        reread: () => invalidateSettingsReads(client),
                      })}
                    />
                  </>
                }
              />
            ))}
            {set.length > 0 ? (
              <Notice
                tone="info"
                title={m.equipment_hidden()}
                actions={
                  <ActionButton
                    action={reversible(
                      { id: "show-unknown-filters", label: m.equipment_show() },
                      // Every value of the rig's Hidden line comes back in one transaction, or none does.
                      () => setMany(observed.equipmentId, set.map((v) => v.value), false, false),
                      {
                        message: m.equipment_shown_notice({ value: formatList(set.map((v) => v.value)) }),
                        command: "rigFiltersSetHidden",
                        changed: (values) => values.length > 0,
                        read: hiddenOf(observed.equipmentId),
                        after: (changed, hiddenBefore) => sortedWithout(hiddenBefore, changed),
                        restore: (_before, _after, changed) => setMany(observed.equipmentId, changed, true, true),
                        reread: () => invalidateSettingsReads(client),
                      },
                    )}
                  />
                }
              >
                {formatList(set.map((v) => v.value))}
              </Notice>
            ) : null}
          </Section>
        )
      })}
      {adding && addingRig ? <AddUnknownFilterDialog rig={addingRig} value={adding.value} open onOpenChange={(open) => !open && setAdding(null)} /> : null}
    </>
  )
}

/** "Add {value}": a new filter on the rig named and matching the value, with the bands the user confirms. */
function AddUnknownFilterDialog({ rig, value, open, onOpenChange }: { rig: Rig; value: string; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, refusing } = useDialogForm<{ bands: Band[] }>(open, () => ({ bands: guessBands(value) }))
  const label = m.settings_save()
  const errors = { bands: values.bands.length > 0 ? undefined : m.equipment_pick_band() }
  // While a save's outcome is unknown (its reply was lost), the request is
  // held as sent: its filter list, list revision and submission id
  // (PLAN-EQ-FR-06). Retry sends it again unchanged, never rebuilt over a
  // refreshed rig list, so a save that committed is answered with its
  // recorded result and the filter is not appended twice. The bands are
  // locked until the outcome is known.
  const createId = useRef(crypto.randomUUID())
  const held = useRef<{ filters: RigFilterInput[]; revision: number; submissionId: string } | null>(null)
  const [unknownOutcome, setUnknownOutcome] = useState(false)
  const save = async () => {
    const sending = held.current ?? {
      filters: [
        ...rig.filters.filters.map((f) => ({ id: f.id, createId: null, name: f.name, matchValues: f.matchValues, bands: f.bands })),
        { id: null, createId: createId.current, name: value, matchValues: [value], bands: values.bands },
      ],
      revision: rig.filters.revision,
      submissionId: crypto.randomUUID(),
    }
    const result = await library.rigFiltersSave(rig.equipment.id, sending.filters, sending.revision, [], [], sending.submissionId)
    const unknown = mayHaveCommitted(result)
    held.current = unknown ? sending : null
    setUnknownOutcome(unknown)
    return result
  }
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.equipment_add_value({ value })}
      confirm={{
        id: "save-unknown-filter",
        label,
        kind: "primary",
        unavailable: blockedByErrors(m, label, errors),
        run: () => refusing(settingsWrite(client, save), {}),
      }}
    >
      <TextField label={m.equipment_name()} value={value} onChange={() => undefined} readOnly />
      <ChoiceListField<Band> label={m.equipment_bands()} value={values.bands} options={BANDS.map((band) => ({ value: band, label: band }))} disabled={unknownOutcome} onChange={(bands) => set({ bands })} error={errors.bands} />
    </FormDialog>
  )
}
