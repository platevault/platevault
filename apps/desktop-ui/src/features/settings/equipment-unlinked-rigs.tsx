/**
 * Settings › Equipment, name-only rigs (era7p, rc.4 F-20): a rig saved with a
 * camera or telescope name that matches no saved record (`library_list_unlinked_rigs`).
 * Each is a notice naming the unmatched parts, with a button that opens the
 * rig's dialog to pick a saved camera and telescope; the library refuses a
 * save that would erase an unmatched name, so the pick is how it is fixed.
 */
import { useQuery } from "@tanstack/react-query"
import { type Rig, type UnlinkedRig } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { Notice } from "@/components/app/feedback"
import { formatList } from "@/lib/format"

export function UnlinkedRigs({ rigs, onPick }: { rigs: readonly Rig[]; onPick: (rig: Rig) => void }) {
  const m = useMessages()
  const unlinked = useQuery(libraryQuery("libraryListUnlinkedRigs"))
  // A failed read shows nothing: the list is a hint, and the save still refuses an erased name.
  const rows: UnlinkedRig[] = (unlinked.data ?? []).filter((u) => rigs.some((r) => r.equipment.id === u.rigId))
  return (
    <>
      {rows.map((u) => {
        const rig = rigs.find((r) => r.equipment.id === u.rigId)
        return (
          <Notice
            key={u.rigId}
            tone="warning"
            title={m.equipment_unlinked_rig({ rig: u.name, parts: formatList([u.camera, u.telescope].filter((p): p is string => p !== null)) })}
            actions={rig ? <ActionButton action={{ id: "pick-unlinked-rig", label: m.equipment_unlinked_rig_pick(), kind: "primary", opensDialog: true, run: () => onPick(rig) }} /> : undefined}
          />
        )
      })}
    </>
  )
}
