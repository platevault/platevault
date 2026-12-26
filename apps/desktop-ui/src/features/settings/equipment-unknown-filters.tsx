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
import { type Band, library, type Rig, type RigFilterInput, type RigHiddenFilter } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { ActionError, Notice } from "@/components/app/feedback"
import { ChoiceListField, TextField } from "@/components/app/fields"
import { fieldBlockers, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { undoable } from "@/components/app/reversible"
import { formatCount, formatList } from "@/lib/format"
import { readFailureText } from "@/components/app/run-result"
import { FILTER_NAME_MAX } from "./equipment-sections"
import { invalidateSettingsReads, mayHaveCommitted, settingsWrite } from "./queries"

/** Every band, in `Band` order. */
const BANDS: readonly Band[] = ["L", "R", "G", "B", "Ha", "SII", "OIII"]

/** Bands a FILTER value most likely passes, to start "Add {value}". The user confirms them. */
export function guessBands(value: string): Band[] {
  const v = value.toLowerCase()
  const found = new Set<Band>()
  // Letter-only boundaries, so "Sharpstar L" or "Alpha" do not hit the Ha pattern
  // while "Ha7nm" and "OIII_3nm" still match (\b would treat digits and "_" as word characters).
  const word = (alternatives: string) => new RegExp(`(?<![a-z])(?:${alternatives})(?![a-z])`)
  if (word("h-?a|h-?alpha").test(v)) found.add("Ha")
  if (word("o-?iii|o3").test(v)) found.add("OIII")
  if (word("s-?ii|s2").test(v)) found.add("SII")
  if (word("extreme|enhance|enhancer|dual|duo").test(v)) {
    found.add("Ha")
    found.add("OIII")
  }
  if (found.size === 0) {
    if (word("l|lum|luminance").test(v)) found.add("L")
    else if (word("r|red").test(v)) found.add("R")
    else if (word("g|green").test(v)) found.add("G")
    else if (word("b|blue").test(v)) found.add("B")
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
        message={readFailureText(m, failed.error)}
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
  // A rig's hidden values are one entity (063 FR-029): one write hides or shows a batch, all or none, and the library keeps the rows it replaced for the Undo.
  const setHidden = (rig: string, values: string[], on: boolean) => settingsWrite(client, () => library.rigFiltersSetHidden(rig, values, on))
  const reread = () => invalidateSettingsReads(client)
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
                    <ActionButton action={{ id: "add-unknown-filter", label: m.equipment_add_value_to_rig({ value: v.value, rig: observed.rigName }), kind: "primary", opensDialog: true, run: () => setAdding({ rig: observed.equipmentId, value: v.value }) }} />
                    <ActionButton
                      action={undoable({ id: "hide-unknown-filter", label: m.equipment_not_now() }, () => setHidden(observed.equipmentId, [v.value], true), {
                        message: m.equipment_hidden_notice({ value: v.value }),
                        reread,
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
                    action={undoable(
                      { id: "show-unknown-filters", label: m.equipment_show() },
                      () =>
                        setHidden(
                          observed.equipmentId,
                          set.map((v) => v.value),
                          false,
                        ),
                      { message: m.equipment_shown_notice({ value: formatList(set.map((v) => v.value)) }), reread },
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
export function AddUnknownFilterDialog({ rig, value, open, onOpenChange, onSaved }: { rig: Rig; value: string; open: boolean; onOpenChange: (open: boolean) => void; onSaved?: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, refusing } = useDialogForm<{ name: string; bands: Band[] }>(open, () => ({ name: value.slice(0, FILTER_NAME_MAX), bands: guessBands(value) }))
  const label = m.settings_save()
  const errors = { bands: values.bands.length > 0 ? undefined : m.equipment_pick_band(), name: values.name.trim() ? undefined : m.settings_name_required() }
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
        { id: null, createId: createId.current, name: values.name.trim(), matchValues: [value], bands: values.bands },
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
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={m.equipment_add_value({ value })}
      confirm={{
        id: "save-unknown-filter",
        label,
        kind: "primary",
        run: () => refusing(settingsWrite(client, save).then((r) => (r.ok && onSaved?.(), r)), {}),
      }}
    >
      <TextField label={m.equipment_name()} value={values.name} onChange={(name) => set({ name })} maxLength={FILTER_NAME_MAX} disabled={unknownOutcome} field="name" error={errors.name} />
      <ChoiceListField<Band> label={m.equipment_bands()} value={values.bands} options={BANDS.map((band) => ({ value: band, label: band }))} disabled={unknownOutcome} onChange={(bands) => set({ bands })} field="bands" error={errors.bands} />
    </FormDialog>
  )
}
