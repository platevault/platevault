/**
 * "Add a camera / location / site" from inside another flow (F-19, with
 * add-rig-overlay.tsx): the Settings form opens in an overlay on top of the
 * caller, so the caller's draft stays where it is. `onSaved` runs once the
 * item is saved, for the caller to read again.
 */
import { useQuery } from "@tanstack/react-query"
import { useEffect, useRef, useState } from "react"
import { useMessages } from "@/app/preferences"
import type { AddFilterProps, AddPrerequisiteProps, LocateApplicationProps, ReconnectProps } from "@/app/add-prerequisite"
import { ActionButton, useAction } from "@/components/app/actions"
import { ProfileDialog } from "./applications-page"
import { CameraDialog } from "./equipment-page"
import { AddUnknownFilterDialog } from "./equipment-unknown-filters"
import { AddLocationDialog, useLocationActions, useLocationRows } from "./locations"
import { profilesQuery, rigsQuery, sitesQuery } from "./queries"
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

/** Adds an unknown FILTER value to a rig's filters; waits for the rig read, whose list revision the save is made over. */
export function AddFilterToRigOverlay({ rigId, value, onSaved }: AddFilterProps) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const rigs = useQuery(rigsQuery())
  const rig = rigs.data?.find((r) => r.equipment.id === rigId)
  return (
    <>
      <ActionButton action={{ id: "add-unknown-filter", label: m.equipment_add_value_to_rig({ value, rig: rig?.equipment.name ?? "" }), opensDialog: true, run: () => setOpen(true), unavailable: rig ? undefined : { action: m.equipment_add_value({ value }), reason: m.common_loading(), blockers: [] } }} />
      {open && rig ? <AddUnknownFilterDialog rig={rig} value={value} open onOpenChange={setOpen} onSaved={onSaved} /> : null}
    </>
  )
}

/**
 * Reconnect (VSEL-FR-09): the location's own Remap flow (folder picker, review,
 * apply) over the caller. Runs once when mounted, so the caller mounts it
 * keyed per click. shortcut: it starts from the location row's Remap action,
 * so a retired location (no actions) does nothing.
 */
export function ReconnectOverlay({ locationId }: ReconnectProps) {
  const { rows } = useLocationRows()
  const { rowActions, dialogs } = useLocationActions(rows)
  const runner = useAction()
  const started = useRef(false)
  useEffect(() => {
    if (started.current || !rows) return
    started.current = true
    const row = rows.find((r) => r.state.location.id === locationId)
    const remap = row ? rowActions(row).find((item) => "id" in item && item.id === "remap") : undefined
    if (remap && "run" in remap) runner.run(remap)
  })
  return (
    <>
      {runner.feedback}
      {dialogs}
    </>
  )
}

/** "Locate {name}": the application's own Edit dialog over the caller; waits for the profile read, whose revision the save is made over. */
export function LocateApplicationOverlay({ profileId, name, onSaved }: LocateApplicationProps) {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const profiles = useQuery(profilesQuery())
  const profile = profiles.data?.find((p) => p.id === profileId)
  return (
    <>
      <ActionButton action={{ id: "locate-application", label: m.settings_locate_named({ name }), opensDialog: true, run: () => setOpen(true), unavailable: profile ? undefined : { action: m.settings_locate_named({ name }), reason: m.common_loading(), blockers: [] } }} />
      {open && profile ? <ProfileDialog profile={profile} seed={null} others={(profiles.data ?? []).filter((p) => p.id !== profile.id)} open onOpenChange={setOpen} onSaved={onSaved} /> : null}
    </>
  )
}
