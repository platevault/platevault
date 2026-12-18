/**
 * Import measurements… (PIX-FR-06/07, J22 S14, S15): Review's status line
 * reads a SubframeSelector CSV into the library's stored proposal
 * (`pix_review_import`), which attaches nothing. The mapping review lists
 * every row as matched, ambiguous, without a frame or held for changed bytes,
 * and every column as mapped or not imported with its reason; a column
 * without units is never shown as a built-in metric. The user confirms once
 * (`pix_confirm_import`); an ambiguous row attaches only to the frame chosen
 * for it, and a frame another row holds is never offered. A row whose frame
 * bytes differ from what PlateVault recorded is held: the other rows still
 * import and the held row is named with its reason. The library hashes every
 * attaching frame again at confirmation and refuses bytes changed since review;
 * the dialog then shows that row as changed. Values read Imported, unverified.
 * The import measures nothing and changes no quality.
 */
import { FileSearch } from "lucide-react"
import { useRef, useState } from "react"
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
import { formatCount, formatExposure, formatTime } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import type { useReviewWrites } from "./queries"
import { pathText } from "@/lib/path-text"

const NONE = "none"
const DASH = "–"

type Phase = { kind: "choose" } | { kind: "reading" } | { kind: "review"; review: ImportReview_Serialize } | { kind: "failed"; message: string }

export interface ImportMeasurementsProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  frames: readonly ReviewFrame_Serialize[]
  writes: ReturnType<typeof useReviewWrites>
  /** Where the notification of a finished import leads. */
  href?: string
}

/**
 * Why a matched row stays unattached: the review hashed its frame's current bytes into the basis, and they cannot be
 * read or differ from the digest PlateVault recorded (the basis fingerprint), or the library refused them as changed
 * since review. Mirrors the library's own hold at confirmation.
 */
export function heldReason(m: Messages, row: ImportRow_Serialize, changed: ReadonlySet<string> = new Set()): string | null {
  if (row.assetId === null || row.basis === null) return null
  if (changed.has(row.assetId)) return m.importdlg_changed_since_review()
  if (row.basis.sha256 === null) return m.importdlg_row_not_attached_unreadable()
  const recorded = row.basis.fingerprint.contentSha256
  return recorded !== null && recorded !== row.basis.sha256 ? m.importdlg_row_not_attached_indexed() : null
}

/** An ambiguous row's choice, told apart from its look-alikes by path, capture time and exposure. */
function candidateLabel(m: Messages, frame: ReviewFrame_Serialize | undefined): string {
  if (!frame) return m.importdlg_outside()
  const { dateObs, exposureSeconds } = frame.asset.effective
  return [frame.display.name, pathText(frame.display.path), dateObs ? formatTime(dateObs) : null, exposureSeconds !== null ? formatExposure(exposureSeconds) : null].filter(Boolean).join(" · ")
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
  return `${m.importdlg_not_imported()} · ${unmappedReason(m, column.reason)}`
}

/** The parser's own reason a column does not import. */
function unmappedReason(m: Messages, reason: string | null): string {
  switch (reason) {
    case "missing_units":
    case "no_declared_units":
      return m.review_import_reason_units()
    case "circular_psf":
      return m.review_import_reason_circular_psf()
    case "not_supported":
      return m.review_import_reason_not_supported()
    default:
      return m.review_import_reason_unknown()
  }
}

export function ImportMeasurementsDialog({ open, onOpenChange, frames, writes, href }: ImportMeasurementsProps) {
  const m = useMessages()
  const [phase, setPhase] = useState<Phase>({ kind: "choose" })
  const [chosen, setChosen] = useState<Record<number, string>>({})
  const [changed, setChanged] = useState<ReadonlySet<string>>(new Set())
  // Each read and each opening or closing takes a new ticket; a read answers only while its ticket is current.
  const reads = useRef(0)
  const [wasOpen, setWasOpen] = useState(open)
  if (open !== wasOpen) {
    setWasOpen(open)
    if (open) {
      setPhase({ kind: "choose" })
      setChosen({})
      setChanged(new Set())
    }
  }
  const openChange = (next: boolean) => {
    reads.current += 1
    onOpenChange(next)
  }
  const review = phase.kind === "review" ? phase.review : null
  const frameOf = (id: string) => frames.find((f) => f.asset.id === id)
  const nameOf = (id: string) => frameOf(id)?.display.name ?? m.importdlg_outside()

  const choose: Action = {
    id: "choose-export",
    label: review ? m.importdlg_choose_again() : m.importdlg_choose_export(),
    icon: FileSearch,
    run: async () => {
      reads.current += 1
      const ticket = reads.current
      const picked = await library.libraryPickFile()
      if (ticket !== reads.current) return
      if (!picked.ok) return setPhase({ kind: "failed", message: failureMessage(m, picked.failure) })
      // A cancelled picker leaves the review as it was.
      if (!picked.data) return
      setPhase({ kind: "reading" })
      const read = await library.pixReviewImport(
        picked.data,
        frames.map((f) => f.asset.id),
      )
      if (ticket !== reads.current) return
      if (!read.ok) {
        const unsupported = read.failure.source === "library" && read.failure.error.code === "unsupported_format"
        return setPhase({ kind: "failed", message: unsupported ? m.importdlg_blocked_unsupported() : failureMessage(m, read.failure) })
      }
      setChosen({})
      setChanged(new Set())
      setPhase({ kind: "review", review: read.data })
    },
  }

  const rows = review?.rows ?? []
  const held = rows.flatMap((row) => {
    const why = heldReason(m, row, changed)
    return why ? [{ row, why }] : []
  })
  const choiceOf = (row: ImportRow_Serialize) => (row.index !== null && chosen[row.index] && !changed.has(chosen[row.index]!) ? chosen[row.index]! : null)
  const resolutions: RowResolution[] = rows.flatMap((row) => {
    const choice = choiceOf(row)
    return row.index !== null && choice ? [{ index: row.index, assetId: choice }] : []
  })
  // One proposed mapping drives the button and the unattached count (J22 S14).
  const attaching = rows.filter((row) => row.assetId !== null && heldReason(m, row, changed) === null).length + resolutions.length
  const unattached = rows.length - attaching
  const taken = (except: ImportRow_Serialize) =>
    new Set(rows.flatMap((row) => (row === except ? [] : row.assetId !== null ? [row.assetId] : (choiceOf(row) ?? []))))
  // A frame refused as changed since review is still attached by the stored proposal: review the export again.
  const stale = rows.some((row) => row.assetId !== null && changed.has(row.assetId))

  const label = m.importdlg_import_rows({ count: attaching })
  const blocked = !review ? m.importdlg_blocked_choose() : stale ? m.importdlg_changed_since_review() : attaching === 0 ? m.importdlg_blocked_no_match() : null
  const confirm: Action = {
    id: "confirm-import",
    label,
    unavailable: blocked ? { action: label, reason: blocked, blockers: [] } : undefined,
    run: async () => {
      const result = await writes.confirmImport(review!.reviewId, resolutions)
      if (result.ok) toast({ message: m.importdlg_attached_summary({ count: result.data.attached.length }), href })
      else if (result.failure.source === "library" && result.failure.error.code === "conflict") {
        const asset = result.failure.error.identity
        if (asset !== null && rows.some((row) => row.assetId === asset || row.candidates.includes(asset))) setChanged((current) => new Set([...current, asset]))
      }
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
            value={choiceOf(row) ?? NONE}
            options={[{ value: NONE, label: m.importdlg_unattached() }, ...row.candidates.filter((id) => !others.has(id) && !changed.has(id)).map((id) => ({ value: id, label: candidateLabel(m, frameOf(id)) }))]}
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
        const why = heldReason(m, row, changed)
        if (why) return row.basis?.sha256 === null ? m.importdlg_badge_unreadable() : m.importdlg_badge_changed()
        return row.assetId === null && !choiceOf(row) ? m.importdlg_unattached() : DASH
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
    <FormDialog open={open} onOpenChange={openChange} title={m.importdlg_title()} size="lg" confirm={confirm}>
      <span role="status">{phase.kind === "reading" ? m.review_import_reading() : review ? m.importdlg_rows_matched({ count: byPath + byName, byPath: formatCount(byPath), byName: formatCount(byName) }) : null}</span>
      <ActionButton action={choose} />
      {phase.kind === "failed" ? <ActionError message={phase.message} /> : null}
      {phase.kind === "choose" ? m.importdlg_blocked_choose() : null}
      {review ? (
        <>
          <KeyValueList
            items={[
              { label: m.importdlg_export_file(), value: <PathText path={pathText(review.source.path)} truncate /> },
              { label: m.importdlg_method(), value: m.review_note_source_imported(), source: [review.moduleVersion, review.psfType].filter(Boolean).join(" · ") || undefined },
              { label: m.importdlg_rows(), value: m.importdlg_attach_none({ count: unattached }) },
            ]}
          />
          <DataTable label={m.importdlg_rows()} rows={rows} columns={rowColumns} getRowId={(row) => String(row.line)} scroll="none" />
          {held.length > 0 ? (
            <ul aria-label={m.importdlg_held_title()}>
              {held.map(({ row, why }) => (
                <li key={row.line}>
                  {m.importdlg_row_n({ n: String(row.line) })}: {why}
                </li>
              ))}
            </ul>
          ) : null}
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
