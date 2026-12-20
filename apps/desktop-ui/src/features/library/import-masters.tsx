/**
 * Import masters (068 CAL-FR-13, CAL-AC-15): pick master files with the native
 * dialog, preview each file's headers and its match (New, New version of a
 * master, Duplicate, or not a master), then confirm. The preview writes
 * nothing. Confirm sends only the files the preview said can be imported, so a
 * Duplicate is never sent, and the library matches them again before it copies
 * them into the Calibration location; its per-file outcomes are authoritative.
 *
 * A model with several cameras in the rigs asks which one the file belongs to
 * (LIB-FR-26); the file is previewed again with the camera named.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, type MasterImportPick, type MasterImportResult, type MasterImportRow, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Column } from "@/components/app/contracts"
import { BoxTable } from "@/components/app/box"
import { ActionError, toast } from "@/components/app/feedback"
import { SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { ActionButton } from "@/components/app/actions"
import { type Messages } from "@/lib/i18n"
import { readError } from "./parts"
import { homeWrite, locationsQuery } from "./queries"

const importable = (row: MasterImportRow) => row.status.status === "new" || row.status.status === "new_version"
const imported = (result: MasterImportResult) => result.outcome.outcome === "imported" || result.outcome.outcome === "imported_version"

/** What the user is told once Confirm settled, from the library's own per-file outcomes. */
export function importSummary(m: Messages, results: readonly MasterImportResult[]): string {
  const done = results.filter(imported).length
  // A file the library found to be a Duplicate meanwhile is skipped, which is no failure.
  const refused = results.filter((r) => !imported(r) && r.outcome.outcome !== "skipped_duplicate").length
  if (done === 0) return m.calibration_import_none_imported()
  return refused > 0 ? m.calibration_import_partly({ imported: done, refused }) : m.calibration_masters_imported({ count: done })
}

function statusLabel(m: Messages, row: MasterImportRow, names: ReadonlyMap<string, string>): string {
  const s = row.status
  switch (s.status) {
    case "new":
      return m.calibration_import_new()
    case "new_version":
      return m.flow_match_version_of({ master: names.get(s.masterId) ?? s.masterId })
    case "duplicate":
      return m.calibration_import_duplicate()
    case "not_master":
      return m.store_cal_not_a_master()
    case "unreadable":
      return m.store_cal_master_unreadable()
  }
}

const KINDS = { dark: "calibration_kind_dark", flat: "calibration_kind_flat", bias: "calibration_kind_bias" } as const

export interface ImportMastersProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Library master names by id, to name the master a New version extends. */
  names: ReadonlyMap<string, string>
}

export function ImportMasters({ open, onOpenChange, names }: ImportMastersProps) {
  const m = useMessages()
  const client = useQueryClient()
  const [picks, setPicks] = useState<MasterImportPick[]>([])
  const [rows, setRows] = useState<MasterImportRow[]>([])
  const [location, setLocation] = useState("")
  const [error, setError] = useState<string | null>(null)
  const [reading, setReading] = useState(false)
  const locations = useQuery({ ...locationsQuery(), enabled: open })
  const targets = (locations.data ?? []).filter(({ location: l }) => l.role === "calibration" && l.lifecycle === "active")
  const into = targets.find(({ location: l }) => l.id === location)?.location.id ?? targets[0]?.location.id ?? ""

  const reset = () => {
    setPicks([])
    setRows([])
    setError(null)
  }
  const changeOpen = (next: boolean) => {
    if (!next) reset()
    onOpenChange(next)
  }
  const fail = (failure: unknown) => setError(readError(m, failure))

  const preview = async (next: MasterImportPick[]) => {
    setReading(true)
    setError(null)
    const result = await library.calibrationImportMastersPreview(next)
    setReading(false)
    if (!result.ok) return fail(result.failure)
    setPicks(next)
    setRows(result.data)
  }
  const pick = async () => {
    setError(null)
    const result = await library.calibrationImportMastersPick()
    if (!result.ok) return fail(result.failure)
    // An empty list is a cancelled dialog: the earlier preview stays as it was.
    if (result.data.length > 0) await preview(result.data.map((path) => ({ path, cameraId: null })))
  }
  const chooseCamera = (index: number, cameraId: string) => void preview(picks.map((p, i) => (i === index ? { ...p, cameraId: cameraId || null } : p)))

  const chosen = rows.flatMap((row, i) => (importable(row) ? [{ row, pick: picks[i]! }] : []))
  const cameraNeeded = chosen.filter(({ row }) => row.chooseCamera.length > 0 && !picks[rows.indexOf(row)]?.cameraId).length
  const label = m.calibration_import_confirm({ count: chosen.length })
  const reason = reading
    ? m.common_loading()
    : rows.length === 0
      ? m.calibration_import_select_files()
      : targets.length === 0
        ? m.calibration_import_no_calibration_location()
        : cameraNeeded > 0
          ? m.calibration_import_cameras_needed({ count: cameraNeeded })
          : chosen.length === 0
            ? m.calibration_import_select_files()
            : null

  const columns: Column<MasterImportRow>[] = [
    { id: "file", static: true, header: m.calibration_import_file(), rowHeader: true, truncate: true, cell: (r) => r.fileName },
    { id: "kind", static: true, header: m.calibration_column_kind(), cell: (r) => (r.kind ? m[KINDS[r.kind]]() : "–") },
    {
      id: "camera",
      static: true,
      header: m.calibration_key_camera(),
      cell: (r) => {
        const index = rows.indexOf(r)
        if (r.chooseCamera.length === 0) return r.camera ?? "–"
        return (
          <SelectField
            label={m.calibration_import_camera_of({ file: r.fileName })}
            hideLabel
            value={picks[index]?.cameraId ?? ""}
            options={[{ value: "", label: m.calibration_import_choose_camera() }, ...r.chooseCamera.map((c) => ({ value: c.cameraId, label: c.name }))]}
            onChange={(next) => chooseCamera(index, next)}
          />
        )
      },
    },
    { id: "gain", static: true, header: m.session_gain_offset(), cell: (r) => (r.gain != null || r.offset != null ? `${r.gain ?? "–"} · ${r.offset ?? "–"}` : "–") },
    { id: "temperature", static: true, header: m.domain_criterion_temperature(), cell: (r) => (r.setTemperatureC != null ? `${r.setTemperatureC} °C` : "–") },
    { id: "exposure", static: true, header: m.domain_criterion_exposure(), cell: (r) => (r.exposureSeconds != null ? `${r.exposureSeconds} s` : "–") },
    { id: "match", static: true, header: m.calibration_import_match(), cell: (r) => statusLabel(m, r, names) },
  ]

  return (
    <FormDialog
      open={open}
      onOpenChange={changeOpen}
      title={m.calibration_import_masters()}
      size="lg"
      confirm={{
        id: "import-masters-confirm",
        label,
        kind: "primary",
        unavailable: reason === null ? undefined : { action: label, reason, blockers: [] },
        run: async (): Promise<ActionResult<MasterImportResult[]>> => {
          const result = await homeWrite(client, () => library.calibrationImportMastersConfirm(into, chosen.map((c) => c.pick)))
          if (result.ok) toast({ message: importSummary(m, result.data) })
          return result
        },
      }}
    >
      {rows.length === 0 ? <p>{m.calibration_import_intro()}</p> : null}
      {error ? <ActionError message={error} /> : null}
      <div>
        <ActionButton action={{ id: "choose-files", label: rows.length > 0 ? m.calibration_import_choose_other() : m.calibration_import_choose_files(), run: () => pick(), unavailable: reading ? { action: m.calibration_import_choose_files(), reason: m.common_loading(), blockers: [] } : undefined }} />
      </div>
      {rows.length > 0 ? (
        <>
          <BoxTable label={m.calibration_import_preview_label()} rows={rows} columns={columns} getRowId={(r) => r.path.display} rowLabel={(r) => r.fileName} />
          {targets.length > 1 ? <SelectField label={m.calibration_import_into()} value={into} options={targets.map(({ location: l }) => ({ value: l.id, label: l.name }))} onChange={setLocation} /> : null}
        </>
      ) : null}
    </FormDialog>
  )
}
