/**
 * What a rig picker shows when the library holds no saved rig: there is
 * nothing to pick, so it offers to add one. The rig form opens in an overlay
 * over the picker's own form (F-19), so its draft stays, and `onCreated`
 * selects the rig once it is saved. The control comes from the shell (app/add-rig.tsx).
 */
import { type AddRigProps, useAddRig } from "@/app/add-rig"
import { useMessages } from "@/app/preferences"

/** Inline, so it can stand as a field's empty line (`ChoiceListField` `empty`) or alone in a section. */
export function NoSavedRigs({ onCreated }: AddRigProps) {
  const m = useMessages()
  const AddRig = useAddRig()
  return (
    <span className="inline-flex flex-wrap items-baseline gap-x-1 text-sm text-muted-foreground">
      <span>{m.rigs_none_saved()}</span>
      {AddRig ? <AddRig onCreated={onCreated} /> : null}
    </span>
  )
}
