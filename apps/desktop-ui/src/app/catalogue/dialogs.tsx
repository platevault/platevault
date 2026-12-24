/**
 * Catalogue entry for the dialogs (design/R9-COMPOSITION-PLAN.md P8, §8.3):
 * ConfirmDialog default, destructive, busy, error, title only and file
 * groups folded and unfolded; FormDialog default, disabled with a reason,
 * busy and error (its `steps`, with an optional step's Skip, are in the
 * step-flow entry). DialogFooter renders inside
 * each. The demo actions write nothing to the store: failures come back as
 * results, so every state can be opened here. Every visible string comes
 * from the message catalogue (catalogue_dialogs_* for reviewer captions).
 */
import { useState } from "react"
import { useMessages } from "@/app/preferences"
import { ActionButton, actionLabel, useAction } from "@/components/app/actions"
import { ConfirmDialog, type ConfirmGroup } from "@/components/app/confirm-dialog"
import type { Action, ConfirmSpec, FileRow } from "@/components/app/contracts"
import { TextField } from "@/components/app/fields"
import { type DialogCommit, FormDialog } from "@/components/app/form-dialog"
import { AddToProjectShell } from "@/components/domain/add-to-project-dialog"
import { Section } from "@/components/app/page"
import { Button } from "@/components/ui/button"
import { formatBytes } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { RIG_NAMES, TARGET_NAMES } from "./fixtures/library"
import { after, libraryFailure, SUCCEEDED } from "./fixtures/results"
import { ComponentSection, Specimen } from "./specimen"
import { d } from "./dev-copy"

const CAPTURES = "/Volumes/Astro-T7/Captures/M31/2026-09-18"
const ARCHIVE = "/Volumes/Archive/M31/2026-09-18"
const WORK = "/Volumes/Astro-T7/Work/M31 LRGB"

const done = () => SUCCEEDED

/** Settles after a moment, so the busy state can be seen. */
const slowly = () => after(1500, SUCCEEDED)

/** A failed write the library says may succeed again: the dialog stays open with the error and Retry. */
const failing = () => after(600, libraryFailure("access_denied", "retry"))

function frames(count: number, filter: string, action: FileRow["action"], to?: string): FileRow[] {
  return Array.from({ length: count }, (_, index) => ({ file: `M31_${filter}_300s_${String(index + 1).padStart(4, "0")}.fits`, from: CAPTURES, to, action, size: 33_554_432 }))
}

/** The Trash groups: unusable frames, two of them staying with their terse reasons, intermediates, and a group with nothing in it. */
function trashGroups(m: Messages, defaultOpen: boolean): ConfirmGroup[] {
  const rejects = frames(6, "L", "trash")
  rejects[1] = { ...rejects[1]!, action: "keep", status: { label: m.domain_trash_read_only() } }
  rejects[3] = { ...rejects[3]!, action: "keep", status: { label: m.equipment_used_by_projects({ count: 1 }), link: { to: "/projects" } } }
  const intermediates: FileRow[] = ["registered", "calibrated", "integrated"].map((stage) => ({ file: `M31_L_${stage}.xisf`, from: WORK, action: "trash", size: 402_653_184 }))
  return [
    { label: m.wrapup_offer_rejects(), rows: rejects, defaultOpen },
    { label: m.run_results_intermediates(), rows: intermediates, defaultOpen },
    { label: m.wrapup_offer_duplicates_label(), rows: [] },
  ]
}

function totals(groups: ConfirmGroup[]) {
  const rows = groups.flatMap((group) => group.rows)
  return { count: rows.length, size: formatBytes(rows.reduce((sum, row) => sum + row.size, 0)), locations: new Set(rows.map((row) => row.from)).size }
}

/** The trigger label of a control that opens a dialog: "Move to Trash…". */
function opener(label: string): string {
  return actionLabel({ id: label, label, opensDialog: true, run: done })
}

interface ConfirmSpecimenProps extends ConfirmSpec {
  caption: string
  onConfirm: DialogCommit
}

/** A ConfirmDialog behind its own trigger, so each state opens on its own. */
function ConfirmSpecimen({ caption, ...spec }: ConfirmSpecimenProps) {
  return (
    <Specimen caption={caption}>
      <ConfirmDialog {...spec} trigger={<Button variant="outline" size="sm">{opener(spec.confirm.label)}</Button>} />
    </Specimen>
  )
}

function ConfirmSpecimens({ archiveName }: { archiveName: string }) {
  const m = useMessages()
  const folded = trashGroups(m, false)
  const unfolded = trashGroups(m, true)
  const sum = totals(folded)
  const trashTitle = d.catalogue_dialogs_trash_title({ count: sum.count })
  const trashSummary = d.catalogue_dialogs_totals({ size: sum.size, count: sum.locations })
  const trash = { label: m.common_move_to_trash(), kind: "destructive" as const }
  const archiveGroups: ConfirmGroup[] = [{ label: m.nav_sessions(), rows: frames(4, "R", "move", ARCHIVE) }]
  const archive = { label: m.wrapup_archive_title() }
  // The default specimen goes through useAction, so a ConfirmSpec on an Action opens the same dialog.
  const runner = useAction()
  const archiveAction: Action = {
    id: "archive",
    label: m.wrapup_archive_title(),
    run: done,
    confirm: { title: m.wrapup_archive_confirm_title({ name: archiveName }), groups: archiveGroups, confirm: archive },
  }
  return (
    <ComponentSection components={["ConfirmDialog"]} description={d.catalogue_dialogs_confirm_caption()} level={3}>
      <div className="space-y-2">
        <Specimen caption={d.catalogue_dialogs_state_default()}>
          <ActionButton action={archiveAction} runner={runner} />
          {runner.dialog}
          {runner.feedback}
        </Specimen>
        <ConfirmSpecimen caption={d.catalogue_dialogs_state_destructive()} title={trashTitle} summary={trashSummary} groups={folded} confirm={trash} onConfirm={done} />
        <ConfirmSpecimen caption={d.catalogue_dialogs_state_folded()} title={trashTitle} groups={folded} confirm={trash} onConfirm={done} />
        <ConfirmSpecimen caption={d.catalogue_dialogs_state_unfolded()} title={trashTitle} summary={trashSummary} groups={unfolded} confirm={trash} onConfirm={done} />
        <ConfirmSpecimen caption={d.catalogue_dialogs_state_busy()} title={m.wrapup_archive_confirm_title({ name: archiveName })} groups={archiveGroups} confirm={archive} onConfirm={slowly} />
        <ConfirmSpecimen caption={d.catalogue_dialogs_state_error()} title={m.wrapup_archive_confirm_title({ name: archiveName })} groups={archiveGroups} confirm={archive} onConfirm={failing} />
        <ConfirmSpecimen caption={d.catalogue_dialogs_state_title_only()} title={m.template_delete_title({ name: archiveName })} confirm={{ label: m.template_delete(), kind: "destructive" }} onConfirm={done} />
      </div>
    </ComponentSection>
  )
}

/** A rename FormDialog: unavailable while the name is empty, then `run` commits it. */
function RenameSpecimen({ caption, name, run, startEmpty = false }: { caption: string; name: string; run: Action["run"]; startEmpty?: boolean }) {
  const m = useMessages()
  const [value, setValue] = useState(startEmpty ? "" : name)
  const empty = value.trim() === ""
  const confirm: Action = {
    id: "rename",
    label: m.equipment_rename(),
    run,
    unavailable: empty ? { action: m.actions_blocked({ action: m.equipment_rename() }), reason: m.settings_name_required(), blockers: [] } : undefined,
  }
  return (
    <Specimen caption={caption}>
      <FormDialog
        title={m.common_rename_title({ name })}
        size="sm"
        confirm={confirm}
        onOpenChange={(open) => {
          if (open) setValue(startEmpty ? "" : name)
        }}
        trigger={<Button variant="outline" size="sm">{opener(m.equipment_rename())}</Button>}
      >
        <TextField label={m.equipment_rig_name()} value={value} onChange={setValue} />
      </FormDialog>
    </Specimen>
  )
}

function FormSpecimens({ rigName }: { rigName: string }) {
  return (
    <ComponentSection components={["FormDialog", "DialogFooter"]} description={d.catalogue_dialogs_form_caption()} level={3}>
      <div className="space-y-2">
        <RenameSpecimen caption={d.catalogue_dialogs_state_default()} name={rigName} run={done} />
        <RenameSpecimen caption={d.catalogue_dialogs_state_unavailable()} name={rigName} run={done} startEmpty />
        <RenameSpecimen caption={d.catalogue_dialogs_state_busy()} name={rigName} run={slowly} />
        <RenameSpecimen caption={d.catalogue_dialogs_state_error()} name={rigName} run={failing} />
      </div>
    </ComponentSection>
  )
}

/** The shared Add to Project dialog on two sample Projects. */
function AddToProjectSpecimen() {
  const m = useMessages()
  const [open, setOpen] = useState(false)
  const [projectId, setProjectId] = useState("p1")
  const names = [TARGET_NAMES[0]!, TARGET_NAMES[1] ?? TARGET_NAMES[0]!]
  return (
    <ComponentSection components={["AddToProjectShell"]} description={d.catalogue_dialogs_form_caption()} level={3}>
      <Specimen caption={d.catalogue_dialogs_state_default()}>
        <Button variant="outline" size="sm" onClick={() => setOpen(true)}>{opener(m.session_add_to_project())}</Button>
        <AddToProjectShell
          open={open}
          onOpenChange={setOpen}
          project={{ value: projectId, options: names.map((name, i) => ({ value: `p${i + 1}`, label: name })), onChange: setProjectId }}
          confirm={{ id: "add-session", label: m.session_add_session(), run: done }}
        />
      </Specimen>
    </ComponentSection>
  )
}

export function DialogsCatalogue() {
  const target = TARGET_NAMES[0]!
  const rig = RIG_NAMES[0]!
  return (
    <Section title={d.catalogue_dialogs_heading()} description={d.catalogue_dialogs_summary()}>
      <div className="space-y-6">
        <ConfirmSpecimens archiveName={target} />
        <FormSpecimens rigName={rig} />
        <AddToProjectSpecimen />
      </div>
    </Section>
  )
}
