/**
 * Import measurements… (PIX-FR-06/07, J22 S14, S15): Review's status line
 * reads a SubframeSelector CSV into the library's stored proposal
 * (`pix_review_import`), which attaches nothing. The mapping review lists
 * every row as matched, ambiguous, without a frame or held for changed bytes,
 * and every column as mapped or not imported with its reason; a column
 * without units is never shown as a built-in metric. The user confirms once
 * (`pix_confirm_import`); an ambiguous row attaches only to the frame chosen
 * for it, and a frame another row holds is never offered. Values read
 * Imported, unverified. The import measures nothing and changes no quality.
 */
import { FileSearch } from "lucide-react"
import { useState } from "react"
import { type ImportColumn, type ImportReview_Serialize, type ImportRow_Serialize, library, type ReviewFrame_Serialize, type RowResolution } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Column } from "@/components/app/contracts"
import { KeyValueList, PathText } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { ActionError, toast } from "@/components/app/feedback"
import { SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import type { useReviewWrites } from "./queries"

const NONE = "none"
const DASH = "–"

type Phase = { kind: "choose" } | { kind: "reading" } | { kind: "review"; review: ImportReview_Serialize } | { kind: "failed"; message: string }

export interface ImportMeasurementsProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  frames: readonly ReviewFrame_Serialize[]
  writes: ReturnType<typeof useReviewWrites>
}

/** Why a matched row stays unattached: its frame's bytes now differ from what PlateVault recorded, or cannot be read. */
export function heldReason(m: Messages, row: ImportRow_Serialize, frames: readonly ReviewFrame_Serialize[]): string | null {
  if (row.assetId === null || row.basis === null) return null
  if (row.basis.sha256 === null) return m.importdlg_row_not_attached_unreadable()
  const recorded = frames.find((f) => f.asset.id === row.assetId)?.asset.fingerprint.contentSha256 ?? null
  return recorded !== null && recorded !== row.basis.sha256 ? m.importdlg_row_not_attached_indexed() : null
}

function matchWord(m: Messages, row: ImportRow_Serialize): string {
  switch (row.match) {
    case "matched_path":
      return m.importdlg_row_matched()
    case "matched_name":
      return m.frame_match_file_name()
    case "ambiguous":
      return m.importdlg_ambiguous()
    case "resolved":
      return m.importdlg_row_attached_by_you()
    case "unmatched":
      return m.importdlg_unmatched()
    case "unparsed":
      return m.importdlg_unknown_frame()
  }
}

/** A column's mapping in words: mapped columns sit next to their built-in metric; others say why they do not import. */
function mappingWord(m: Messages, column: ImportColumn): string {
  if (column.class === "mapped") {
    if (column.header === "FWHM") return m.importdlg_note_fwhm()
    if (column.header === "Eccentricity") return m.importdlg_note_eccentricity()
    if (column.header === "Stars") return m.importdlg_note_stars()
    return m.review_import_imported_unverified()
  }
  if (column.class === "excluded" || column.reason === "decision_not_imported") return m.importdlg_note_approved()
  const why = column.reason === "missing_units" || column.reason === "no_declared_units" ? m.review_import_reason_units() : m.review_import_reason_unknown()
  return `${m.importdlg_not_imported()} · ${why}`
}

export function ImportMeasurementsDialog({ open, onOpenChange, frames, writes }: ImportMeasurementsProps) {
  const m = useMessages()
  const [phase, setPhase] = useState<Phase>({ kind: "choose" })
  const [chosen, setChosen] = useState<Record<number, string>>({})
  const [wasOpen, setWasOpen] = useState(open)
  if (open !== wasOpen) {
    setWasOpen(open)
    if (open) {
      setPhase({ kind: "choose" })
      setChosen({})
    }
  }
  const review = phase.kind === "review" ? phase.review : null
  const nameOf = (id: string) => frames.find((f) => f.asset.id === id)?.display.name ?? m.importdlg_outside()

  const choose: Action = {
    id: "choose-export",
    label: review ? m.importdlg_choose_again() : m.importdlg_choose_export(),
    icon: FileSearch,
    run: async () => {
      const picked = await library.libraryPickFile()
      if (!picked.ok) return setPhase({ kind: "failed", message: failureMessage(m, picked.failure) })
      // A cancelled picker leaves the review as it was.
      if (!picked.data) return
      setPhase({ kind: "reading" })
      const read = await library.pixReviewImport(
        picked.data,
        frames.map((f) => f.asset.id),
      )
      if (!read.ok) {
        const unsupported = read.failure.source === "library" && read.failure.error.code === "unsupported_format"
        return setPhase({ kind: "failed", message: unsupported ? m.importdlg_blocked_unsupported() : failureMessage(m, read.failure) })
      }
      setChosen({})
      setPhase({ kind: "review", review: read.data })
    },
  }

  const rows = review?.rows ?? []
  const held = rows.filter((row) => heldReason(m, row, frames) !== null)
  const resolutions: RowResolution[] = rows.flatMap((row) => (row.index !== null && chosen[row.index] ? [{ index: row.index, assetId: chosen[row.index]! }] : []))
  const attaching = rows.filter((row) => row.assetId !== null && heldReason(m, row, frames) === null).length + resolutions.length
  const taken = (except: ImportRow_Serialize) =>
    new Set(rows.flatMap((row) => (row === except ? [] : row.assetId !== null ? [row.assetId] : row.index !== null && chosen[row.index] ? [chosen[row.index]!] : [])))

  const label = m.importdlg_import_rows({ count: attaching })
  const blocked = !review ? m.importdlg_blocked_choose() : held.length > 0 ? heldReason(m, held[0]!, frames) : attaching === 0 ? m.importdlg_blocked_no_match() : null
  const confirm: Action = {
    id: "confirm-import",
    label,
    unavailable: blocked ? { action: label, reason: blocked, blockers: [] } : undefined,
    run: async () => {
      const result = await writes.confirmImport(review!.reviewId, resolutions)
      if (result.ok) toast({ message: m.importdlg_attached_summary({ count: result.data.attached.length }) })
      return result
    },
  }

  const rowColumns: Column<ImportRow_Serialize>[] = [
    { id: "row", header: m.importdlg_col_row(), rowHeader: true, static: true, cell: (row) => m.importdlg_row_n({ n: String(row.line) }) },
    { id: "file", header: m.importdlg_col_file(), truncate: true, static: true, cell: (row) => <PathText path={row.file} truncate /> },
    { id: "match", header: m.importdlg_col_match(), static: true, cell: (row) => matchWord(m, row) },
    {
      id: "frame",
      header: m.importdlg_col_frame(),
      static: true,
      cell: (row) => {
        if (row.assetId !== null) return nameOf(row.assetId)
        if (row.match !== "ambiguous" || row.index === null) return DASH
        const index = row.index
        const others = taken(row)
        return (
          <SelectField
            label={m.importdlg_attach_to()}
            hideLabel
            value={chosen[index] ?? NONE}
            options={[{ value: NONE, label: m.importdlg_unattached() }, ...row.candidates.filter((id) => !others.has(id)).map((id) => ({ value: id, label: nameOf(id) }))]}
            onChange={(next) => setChosen((current) => ({ ...current, [index]: next === NONE ? "" : next }))}
          />
        )
      },
    },
    {
      id: "note",
      header: m.importdlg_col_note(),
      static: true,
      cell: (row) => {
        const why = heldReason(m, row, frames)
        if (why) return row.basis?.sha256 === null ? m.importdlg_badge_unreadable() : m.importdlg_badge_changed()
        return row.assetId === null && !(row.index !== null && chosen[row.index]) ? m.importdlg_unattached() : DASH
      },
    },
  ]

  const mappingColumns: Column<ImportColumn>[] = [
    { id: "header", header: m.importdlg_col_csv(), rowHeader: true, static: true, cell: (column) => column.header },
    { id: "unit", header: m.importdlg_col_unit(), static: true, cell: (column) => column.units ?? DASH },
    { id: "mapping", header: m.importdlg_col_mapping(), static: true, cell: (column) => mappingWord(m, column) },
  ]

  const count = (match: ImportRow_Serialize["match"]) => rows.filter((row) => row.match === match).length
  const byPath = count("matched_path")
  const byName = count("matched_name")

  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={m.importdlg_title()} size="lg" confirm={confirm}>
      <span role="status">{phase.kind === "reading" ? m.review_import_reading() : review ? m.importdlg_rows_matched({ count: byPath + byName, byPath: formatCount(byPath), byName: formatCount(byName) }) : null}</span>
      <ActionButton action={choose} />
      {phase.kind === "failed" ? <ActionError message={phase.message} /> : null}
      {phase.kind === "choose" ? m.importdlg_blocked_choose() : null}
      {review ? (
        <>
          <KeyValueList
            items={[
              { label: m.importdlg_export_file(), value: <PathText path={review.source.path.display} truncate /> },
              { label: m.importdlg_method(), value: m.review_note_source_imported(), source: [review.moduleVersion, review.psfType].filter(Boolean).join(" · ") || undefined },
              { label: m.importdlg_rows(), value: m.importdlg_attach_none({ count: rows.filter((row) => row.assetId === null).length }) },
            ]}
          />
          <DataTable label={m.importdlg_rows()} rows={rows} columns={rowColumns} getRowId={(row) => String(row.line)} scroll="none" />
          <DataTable
            label={m.importdlg_column_mapping()}
            rows={review.columns.filter((column) => column.class !== "identity")}
            columns={mappingColumns}
            getRowId={(column) => String(column.position)}
            scroll="none"
          />
        </>
      ) : null}
    </FormDialog>
  )
}
