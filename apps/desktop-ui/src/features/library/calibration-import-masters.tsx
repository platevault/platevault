/**
 * Calibration › Import masters (CAL-FR-13, CAL-AC-15; astro_plan-4pl69): pick
 * master files with the OS chooser, read each file's headers and its match
 * against the library (New, New version, Duplicate, or why it is no master),
 * then confirm. The preview writes nothing; Import re-reads and re-matches in
 * the library, so its per-file outcomes are the answer. A file whose model the
 * rigs hold in several cameras waits for the user's camera choice, and a
 * choice re-reads the preview with the same files.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useRef, useState } from "react"
import { type ActionResult, library, type LocationState, type MasterImportOutcome, type MasterImportPick, type MasterImportResult, type MasterImportRow, type MasterReceiver } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column } from "@/components/app/contracts"
import { ChoiceListField, SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { formatCount, formatExposure, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { pathKey } from "@/lib/native-path"
import { nameText } from "@/lib/path-text"
import { OwnCopyTrash } from "./calibration-own-copy"
import { readError } from "./parts"
import { homeWrite, locationsQuery } from "./queries"

/** The master an Add version dialog adds to (CAL-FR-14): only a file matching it as a New version can be added. */
export interface VersionTarget {
  id: string
  name: string
}

const importable = (row: MasterImportRow, target?: VersionTarget) =>
  target ? row.status.status === "new_version" && row.status.masterId === target.id : row.status.status === "new" || row.status.status === "new_version"
/** "Ha · 12 Oct": a session the master is offered to. */
const receiverText = (r: MasterReceiver) => [r.filter, r.night ? formatNight(r.night) : null].filter(Boolean).join(" · ") || "–"
const sessionsText = (list: readonly MasterReceiver[]) => list.map(receiverText).join(", ")
const imported = (outcome: MasterImportOutcome) => outcome.outcome === "imported" || outcome.outcome === "imported_version"

function statusText(m: Messages, row: MasterImportRow, target?: VersionTarget): string {
  if (target && (row.status.status === "new" || (row.status.status === "new_version" && row.status.masterId !== target.id))) return m.calibration_add_version_incompatible()
  switch (row.status.status) {
    case "new":
      return m.status_new()
    case "new_version":
      return m.status_new_version()
    case "duplicate":
      return m.calibration_import_status_duplicate()
    case "not_master":
      return m.status_not_a_master()
    case "unreadable":
      return m.status_unreadable()
  }
}

export interface ImportMastersDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** The words for what the import did, shown on the page once the dialog closes. */
  onSettled: (summary: string) => void
  /** Add version…: one file is previewed against this master and added to it as a version. */
  target?: VersionTarget
}

export function ImportMastersDialog({ open, onOpenChange, onSettled, target }: ImportMastersDialogProps) {
  const m = useMessages()
  const client = useQueryClient()
  const [picks, setPicks] = useState<MasterImportPick[]>([])
  const [rows, setRows] = useState<MasterImportRow[]>([])
  const [unticked, setUnticked] = useState<ReadonlySet<number>>(new Set())
  // The opt-ins, unticked until the user ticks them (LIB-AC-41): "<row>:also" and "<row>:better".
  const [optIns, setOptIns] = useState<ReadonlySet<string>>(new Set())
  const [chosenLocation, setLocation] = useState("")
  const [previewError, setPreviewError] = useState<string | null>(null)
  // Files the import refused for PlateVault's own copy at the destination (CAL-FR-07): each offers the reviewed Move to Trash, then imports again.
  const [refused, setRefused] = useState<{ pick: MasterImportPick; operationId: string }[]>([])
  const [retryError, setRetryError] = useState<string | null>(null)
  // A confirm closes the dialog; with refusals to answer it stays open.
  const keepOpen = useRef(false)
  const locations = useQuery({ ...locationsQuery(), enabled: open })
  const calibration = (locations.data ?? []).filter((l: LocationState) => l.location.role === "calibration" && l.location.lifecycle === "active")
  const locationId = calibration.some((l) => l.location.id === chosenLocation) ? chosenLocation : (calibration[0]?.location.id ?? "")

  const preview = async (next: MasterImportPick[], fresh: boolean): Promise<ActionResult<unknown>> => {
    const result = await library.calibrationImportMastersPreview(next)
    if (!result.ok) return result
    setPicks(next)
    setRows(result.data)
    // A new pick numbers different files, so its ticks start again; a camera choice re-reads the same files.
    if (fresh) {
      setUnticked(new Set())
      setOptIns(new Set())
    }
    return result
  }
  const choose: Action = {
    id: "import-masters-choose",
    label: target ? m.calibration_add_version_choose_file() : m.calibration_import_choose_files(),
    opensDialog: true,
    run: async () => {
      const picked = await library.calibrationImportMastersPick()
      if (!picked.ok) return picked
      // An empty list is a cancel.
      if (picked.data.length === 0) return
      // Add version takes one file: one dated version.
      return preview((target ? picked.data.slice(0, 1) : picked.data).map((path) => ({ path, cameraId: null })), true)
    },
  }
  const reset = () => {
    setPicks([])
    setRows([])
    setUnticked(new Set())
    setOptIns(new Set())
    setPreviewError(null)
    setRefused([])
    setRetryError(null)
  }
  const retry = async (entry: { pick: MasterImportPick; operationId: string }) => {
    setRetryError(null)
    const result = await homeWrite(client, () => library.calibrationImportMastersConfirm(locationId, [entry.pick]))
    if (!result.ok) return setRetryError(failureMessage(m, result.failure))
    const outcome = result.data[0]?.outcome
    if (outcome?.outcome === "own_copy") {
      const operationId = outcome.operationId
      return setRefused((all) => all.map((r) => (r === entry ? { ...r, operationId } : r)))
    }
    onSettled(outcome && imported(outcome) ? (target ? m.calibration_add_version_added({ master: target.name }) : m.calibration_import_imported({ count: formatCount(1) })) : m.calibration_import_none_imported())
    const rest = refused.filter((r) => r !== entry)
    setRefused(rest)
    if (rest.length === 0) {
      keepOpen.current = false
      onOpenChange(false)
    }
  }

  const selected = rows.map((row, i) => ({ row, i })).filter(({ row, i }) => importable(row, target) && !unticked.has(i))
  const waitingForCamera = selected.filter(({ row }) => row.chooseCamera.length > 0)
  const label = target ? m.calibration_add_version() : m.calibration_import_confirm({ count: formatCount(selected.length) })
  const blockers = [
    ...(selected.length === 0 ? [{ label: m.calibration_import_select_files() }] : []),
    ...(waitingForCamera.length ? [{ label: m.calibration_import_cameras_needed({ count: waitingForCamera.length }) }] : []),
    ...(calibration.length === 0 ? [{ label: m.calibration_import_no_location() }] : []),
  ]
  const confirm: Action = {
    id: "import-masters-confirm",
    label,
    unavailable: blockers.length ? { action: label, reason: m.calibration_import_select_files(), blockers } : undefined,
    run: async () => {
      const sent = selected.map(({ i }) => picks[i]!)
      const result = await homeWrite(client, () => library.calibrationImportMastersConfirm(locationId, sent))
      if (result.ok) {
        const done = result.data.filter((r: MasterImportResult) => imported(r.outcome)).length
        // Each ticked session is reassigned at the generation the review showed; one that changed since keeps what it had.
        let kept = false
        for (const [k, { i }] of selected.entries()) {
          const row = rows[i]!
          const outcome = result.data[k]?.outcome
          const revision = result.data[k]?.masterRevision
          if (!outcome || !imported(outcome) || revision == null || row.kind === null || !("masterId" in outcome)) continue
          const ticked = [...(optIns.has(`${i}:also`) ? row.receiving.alsoUseFor : []), ...(optIns.has(`${i}:better`) ? row.receiving.betterFor : [])]
          for (const session of ticked) {
            const reassigned = await library.calibrationReassign(session.sessionId, row.kind, { form: "master", masterId: outcome.masterId, revision }, session.generation, [])
            if (!reassigned.ok) kept = true
          }
        }
        // Results follow the order of the picks sent.
        const own = result.data.flatMap((r: MasterImportResult, k: number) => (r.outcome.outcome === "own_copy" ? [{ pick: sent[k]!, operationId: r.outcome.operationId }] : []))
        const summary = target && done === 1 ? m.calibration_add_version_added({ master: target.name }) : done === 0 ? m.calibration_import_none_imported() : done === result.data.length ? m.calibration_import_imported({ count: formatCount(done) }) : m.calibration_import_partly({ imported: formatCount(done), refused: formatCount(result.data.length - done) })
        onSettled(kept ? `${summary} ${m.calibration_import_repin_kept()}` : summary)
        reset()
        setRefused(own)
        keepOpen.current = own.length > 0
      }
      return result
    },
  }

  const columns: Column<MasterImportRow>[] = [
    { id: "file", header: m.calibration_master(), rowHeader: true, truncate: true, sortValue: (r) => r.fileName, cell: (r) => r.fileName },
    { id: "kind", header: m.calibration_column_kind(), sortValue: (r) => r.kind ?? "", cell: (r) => (r.kind === "dark" ? m.calibration_kind_dark() : r.kind === "flat" ? m.calibration_kind_flat() : r.kind === "bias" ? m.calibration_kind_bias() : "–") },
    { id: "camera", header: m.calibration_key_camera(), sortValue: (r) => r.camera ?? "", cell: (r) => r.camera ?? "–" },
    { id: "gain", header: m.domain_criterion_gain(), sortValue: (r) => r.gain ?? -1, cell: (r) => (r.gain === null ? "–" : formatCount(r.gain)) },
    { id: "offset", header: m.domain_criterion_offset(), sortValue: (r) => r.offset ?? -1, cell: (r) => (r.offset === null ? "–" : formatCount(r.offset)) },
    { id: "temperature", header: m.domain_criterion_temperature(), sortValue: (r) => r.setTemperatureC ?? -999, cell: (r) => (r.setTemperatureC === null ? "–" : `${Math.round(r.setTemperatureC)} °C`) },
    { id: "exposure", header: m.calibration_key_exposure(), sortValue: (r) => r.exposureSeconds ?? -1, cell: (r) => (r.exposureSeconds === null ? "–" : formatExposure(r.exposureSeconds)) },
    { id: "match", header: m.calibration_import_match(), sortValue: (r) => statusText(m, r, target), cell: (r) => statusText(m, r, target) },
  ]
  return (
    <FormDialog
      title={target ? m.store_cal_label_add_version({ master: target.name }) : m.calibration_import_masters()}
      size="lg"
      open={open}
      onOpenChange={(next) => {
        if (!next && keepOpen.current) {
          keepOpen.current = false
          return
        }
        if (!next) reset()
        onOpenChange(next)
      }}
      confirm={confirm}
    >
      <div>
        <ActionButton action={choose} size="default" />
      </div>
      {rows.length ? (
        <>
          <BoxTable label={m.calibration_import_preview_label()} rows={rows} columns={columns} getRowId={(r) => pathKey(r.path)} rowLabel={(r) => r.fileName} />
          <ChoiceListField
            label={m.calibration_import_files_label()}
            value={rows.flatMap((r, i) => (importable(r, target) && !unticked.has(i) ? [String(i)] : []))}
            options={rows.flatMap((r, i) => (importable(r, target) ? [{ value: String(i), label: r.fileName }] : []))}
            onChange={(ticked) => setUnticked(new Set(rows.flatMap((r, i) => (importable(r, target) && !ticked.includes(String(i)) ? [i] : []))))}
          />
          {rows.map((r, i) => {
            if (!importable(r, target) || unticked.has(i)) return null
            const { usedFor, alsoUseFor, betterFor } = r.receiving
            const options = [
              ...(alsoUseFor.length ? [{ value: "also", label: m.calibration_import_also_use({ sessions: sessionsText(alsoUseFor) }) }] : []),
              ...(betterFor.length ? [{ value: "better", label: m.calibration_import_better_for({ sessions: sessionsText(betterFor) }) }] : []),
            ]
            return (
              <div key={`receiving:${pathKey(r.path)}`}>
                <p>{usedFor.length ? m.import_used_for({ sessions: sessionsText(usedFor) }) : m.import_used_for_none()}</p>
                {options.length ? (
                  <ChoiceListField
                    label={r.fileName}
                    value={options.filter((o) => optIns.has(`${i}:${o.value}`)).map((o) => o.value)}
                    options={options}
                    onChange={(ticked) => setOptIns((all) => new Set([...[...all].filter((key) => !key.startsWith(`${i}:`)), ...ticked.map((value) => `${i}:${value}`)]))}
                  />
                ) : null}
              </div>
            )
          })}
          {rows.map((r, i) =>
            r.chooseCamera.length ? (
              <SelectField
                key={pathKey(r.path)}
                label={m.calibration_import_camera_of({ file: r.fileName })}
                value={picks[i]?.cameraId ?? ""}
                options={[{ value: "", label: m.calibration_import_choose_camera() }, ...r.chooseCamera.map((c) => ({ value: c.cameraId, label: c.name }))]}
                onChange={(cameraId) => void preview(picks.map((p, j) => (j === i ? { ...p, cameraId: cameraId || null } : p)), false).then((r) => setPreviewError(r.ok ? null : failureMessage(m, r.failure)))}
              />
            ) : null,
          )}
          {previewError ? <p role="alert">{previewError}</p> : null}
          {calibration.length ? (
            <SelectField label={m.calibration_import_location()} value={locationId} options={calibration.map((l) => ({ value: l.location.id, label: l.location.name }))} onChange={setLocation} />
          ) : locations.error ? (
            <p role="alert">{readError(m, locations.error)}</p>
          ) : null}
        </>
      ) : null}
      {refused.map((r) => (
        <div key={`${pathKey(r.pick.path)}:${r.operationId}`}>
          <p role="alert">{m.calibration_import_own_copy({ file: nameText(r.pick.path) })}</p>
          <OwnCopyTrash operationId={r.operationId} onTrashed={() => void retry(r)} />
        </div>
      ))}
      {retryError ? <p role="alert">{retryError}</p> : null}
    </FormDialog>
  )
}
