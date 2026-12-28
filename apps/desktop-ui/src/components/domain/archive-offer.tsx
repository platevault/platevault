import type { ArchiveSessionOffer, ReasonCode, TrashCandidate } from "@/api/ipc"
import { BoxTable } from "@/components/app/box"
import { FileTable } from "@/components/app/confirm-dialog"
import type { Column, FileRow } from "@/components/app/contracts"
import { Notice } from "@/components/app/feedback"
import type { Messages } from "@/lib/i18n"
import { pathText } from "@/lib/path-text"

// The archive and Trash offers Wrap up, Sessions and Library cleanup all show: one rule for what moves, one wording for why not.

/** A session the archive can move: nothing keeps it, nothing holds it, and it has files. */
export const movable = (s: ArchiveSessionOffer) => s.keptBy.length === 0 && s.hold === null && s.files.length > 0

/** Why a session moves or stays. `reasonOf` is the caller's wording for a hold's code, which differs by feature. */
export function offerStatus(m: Messages, offer: ArchiveSessionOffer, reasonOf: (code: ReasonCode) => string): string {
  if (offer.keptBy.length > 0) return m.wrapup_stays_used_by({ names: offer.keptBy.join(", ") })
  if (offer.hold) return reasonOf(offer.hold.code)
  return offer.files.length === 0 ? m.wrapup_nothing_to_archive() : m.wrapup_moves()
}

/** A session's own files, from and to, opened under its row (STO-FR-06). */
export function sessionFiles(m: Messages, name: string, offer: ArchiveSessionOffer) {
  return <FileTable label={m.wrapup_archive_session_files({ session: name })} rows={offer.files.map((f): FileRow => ({ file: pathText(f.from), from: pathText(f.from), to: pathText(f.to), action: "move", size: f.sizeBytes }))} />
}

/** Each file an item moves to Trash, with the copy a duplicate keeps (J27 S13). */
export function trashRows(m: Messages, items: TrashCandidate[]): FileRow[] {
  return items.flatMap((item) =>
    item.files.map((f): FileRow => ({
      file: pathText(f),
      from: pathText(f),
      action: "trash",
      size: item.files.length > 0 ? Math.round(item.sizeBytes / item.files.length) : 0,
      status: item.kept ? { label: m.wrapup_keeps_copy({ name: pathText(item.kept) }) } : undefined,
    })),
  )
}

/** The files a step left in place, each with why; a function, not a component, so the catalogue need not list it. */
export function keptNotice(m: Messages, kept: { path: string; reason: string }[]) {
  if (kept.length === 0) return null
  const columns: Column<(typeof kept)[number]>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => r.path, sortValue: (r) => r.path, rowHeader: true, truncate: true },
    { id: "reason", header: m.dialog_col_status(), cell: (r) => r.reason, sortValue: (r) => r.reason, truncate: true },
  ]
  const title = m.wrapup_kept_in_place({ count: kept.length })
  return (
    <Notice tone="warning" title={title}>
      <BoxTable label={title} rows={kept} columns={columns} getRowId={(r) => r.path} />
    </Notice>
  )
}
