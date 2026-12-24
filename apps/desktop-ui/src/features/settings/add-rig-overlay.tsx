/**
 * "Add a rig" from inside another form (F-19): the rig form opens in an
 * overlay on top of the caller's own dialog, so the caller's draft stays
 * where it is. Once the rig is saved the caller selects it (`onCreated`).
 * The button waits for the camera, telescope and reducer reads, so the rig
 * form never starts from a partial pick list.
 */
import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { camerasQuery } from "./queries"
import { reducersQuery, telescopesQuery } from "./equipment-queries"
import { RigDialog } from "./rig-dialog"

export function AddRigOverlay({ onCreated }: { onCreated: (rigId: string) => void }) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const cameras = useQuery(camerasQuery())
  const telescopes = useQuery(telescopesQuery())
  const reducers = useQuery(reducersQuery())
  const ready = cameras.data !== undefined && telescopes.data !== undefined && reducers.data !== undefined
  return (
    <>
      <ActionButton action={{ id: "add-rig", label: m.rigs_add_one(), opensDialog: true, run: () => setOpen(true), unavailable: ready ? undefined : { action: m.rigs_add_one(), reason: m.common_loading(), blockers: [] } }} />
      {open && ready ? <RigDialog rig={null} gone={false} open onOpenChange={setOpen} components={{ cameras: cameras.data, telescopes: telescopes.data, reducers: reducers.data }} versions={[]} onSaved={onCreated} /> : null}
    </>
  )
}
