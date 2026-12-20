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
import { useState } from "react"
import { type ActionResult, library, type LocationState, type MasterImportOutcome, type MasterImportPick, type MasterImportResult, type MasterImportRow } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column } from "@/components/app/contracts"
import { ChoiceListField, SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { formatCount, formatExposure } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { pathKey } from "@/lib/native-path"
import { readError } from "./parts"
import { homeWrite, locationsQuery } from "./queries"

const importable = (row: MasterImportRow) => row.status.status === "new" || row.status.status === "new_version"
const imported = (outcome: MasterImportOutcome) => outcome.outcome === "imported" || outcome.outcome === "imported_version"

function statusText(m: Messages, row: MasterImportRow): string {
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
}

export function ImportMastersDialog({ open, onOpenChange, onSettled }: ImportMastersDialogProps) {
  const m = useMessages()
  const client = useQueryClient()
  const [picks, setPicks] = useState<MasterImportPick[]>([])
  const [rows, setRows] = useState<MasterImportRow[]>([])
  const [unticked, setUnticked] = useState<ReadonlySet<number>>(new Set())
  const [chosenLocation, setLocation] = useState("")
  const [previewError, setPreviewError] = useState<string | null>(null)
  const locations = useQuery({ ...locationsQuery(), enabled: open })
  const calibration = (locations.data ?? []).filter((l: LocationState) => l.location.role === "calibration" && l.location.lifecycle === "active")
  const locationId = calibration.some((l) => l.location.id === chosenLocation) ? chosenLocation : (calibration[0]?.location.id ?? "")

  const preview = async (next: MasterImportPick[], fresh: boolean): Promise<ActionResult<unknown>> => {
    const result = await library.calibrationImportMastersPreview(next)
    if (!result.ok) return result
    setPicks(next)
    setRows(result.data)
    // A new pick numbers different files, so its ticks start again; a camera choice re-reads the same files.
    if (fresh) setUnticked(new Set())
    return result
  }
  const choose: Action = {
    id: "import-masters-choose",
    label: m.calibration_import_choose_files(),
    opensDialog: true,
    run: async () => {
      const picked = await library.calibrationImportMastersPick()
      if (!picked.ok) return picked
      // An empty list is a cancel.
      if (picked.data.length === 0) return
      return preview(picked.data.map((path) => ({ path, cameraId: null })), true)
    },
  }
  const reset = () => {
    setPicks([])
    setRows([])
    setUnticked(new Set())
    setPreviewError(null)
  }

  const selected = rows.map((row, i) => ({ row, i })).filter(({ row, i }) => importable(row) && !unticked.has(i))
  const waitingForCamera = selected.filter(({ row }) => row.chooseCamera.length > 0)
  const label = m.calibration_import_confirm({ count: formatCount(selected.length) })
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
      const result = await homeWrite(client, () => library.calibrationImportMastersConfirm(locationId, selected.map(({ i }) => picks[i]!)))
      if (result.ok) {
        const done = result.data.filter((r: MasterImportResult) => imported(r.outcome)).length
        onSettled(done === 0 ? m.calibration_import_none_imported() : done === result.data.length ? m.calibration_import_imported({ count: formatCount(done) }) : m.calibration_import_partly({ imported: formatCount(done), refused: formatCount(result.data.length - done) }))
        reset()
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
    { id: "match", header: m.calibration_import_match(), sortValue: (r) => statusText(m, r), cell: (r) => statusText(m, r) },
  ]
  return (
    <FormDialog
      title={m.calibration_import_masters()}
      size="lg"
      open={open}
      onOpenChange={(next) => {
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
            value={rows.flatMap((r, i) => (importable(r) && !unticked.has(i) ? [String(i)] : []))}
            options={rows.flatMap((r, i) => (importable(r) ? [{ value: String(i), label: r.fileName }] : []))}
            onChange={(ticked) => setUnticked(new Set(rows.flatMap((r, i) => (importable(r) && !ticked.includes(String(i)) ? [i] : []))))}
          />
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
    </FormDialog>
  )
}
