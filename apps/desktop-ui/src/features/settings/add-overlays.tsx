/**
 * "Add a camera / location / site" from inside another flow (F-19, with
 * add-rig-overlay.tsx): the Settings form opens in an overlay on top of the
 * caller, so the caller's draft stays where it is. `onSaved` runs once the
 * item is saved, for the caller to read again.
 */
import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { useMessages } from "@/app/preferences"
import type { AddPrerequisiteProps } from "@/app/add-prerequisite"
import { ActionButton } from "@/components/app/actions"
import { CameraDialog } from "./equipment-page"
import { AddLocationDialog } from "./locations"
import { sitesQuery } from "./queries"
import { SiteDialog } from "./sites-page"

export function AddCameraOverlay({ onSaved }: AddPrerequisiteProps) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  return (
    <>
      <ActionButton action={{ id: "add-camera", label: m.equipment_add_camera(), opensDialog: true, run: () => setOpen(true) }} />
      {open ? <CameraDialog camera={null} gone={false} open onOpenChange={setOpen} onSaved={onSaved} /> : null}
    </>
  )
}

export function AddLocationOverlay({ onSaved }: AddPrerequisiteProps) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  return (
    <>
      <ActionButton action={{ id: "add-location", label: m.storage_add_location(), opensDialog: true, run: () => setOpen(true) }} />
      {open ? <AddLocationDialog role={null} open onOpenChange={setOpen} onSaved={onSaved} /> : null}
    </>
  )
}

/** Waits for the site read, which the dialog checks a new name against. */
export function AddSiteOverlay({ onSaved }: AddPrerequisiteProps) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const sites = useQuery(sitesQuery())
  const ready = sites.data !== undefined
  return (
    <>
      <ActionButton action={{ id: "add-site", label: m.tonight_add_site(), opensDialog: true, run: () => setOpen(true), unavailable: ready ? undefined : { action: m.tonight_add_site(), reason: m.common_loading(), blockers: [] } }} />
      {open && ready ? <SiteDialog site={null} sites={sites.data.sites} open onOpenChange={setOpen} onSaved={onSaved} /> : null}
    </>
  )
}
