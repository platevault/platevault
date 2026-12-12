/**
 * Sessions › Clean up library… (071 STO-FR-18, D-W156; 064 LIB-FR-22): the
 * library's two clean-ups outside any Project, from `library_cleanup_review`.
 *
 * - Unusable frames: "Move N Unusable frames to Trash (size)", each frame
 *   with every copy it moves.
 * - Duplicate copies: "Move N duplicate copies to Trash (size)", each extra
 *   copy with the copy it keeps.
 *
 * Nothing is preselected: the user ticks items. Each group lists what it
 * refuses (in use by an open Project's View, pinned, ChangedContent) with
 * its reason. Move to Trash sends the review's digest with the ticked items;
 * a refused digest (`conflict`) re-reads the review and keeps the action
 * unavailable until a new review is on screen. The page shows what moved and
 * every item that stayed, with why.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Fragment, useState } from "react"
import { type ActionResult, library, type LibraryCleanupPick, type LibraryCleanupReport, type NativePathWire, type TrashCandidate, type TrashGroup, type TrashGroupOffer, type TrashRefusal } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import { FileReview } from "@/components/app/confirm-dialog"
import type { Action, Column, FileRow } from "@/components/app/contracts"
import { ActionError, Notice, type PageNotice, TableSkeleton } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { formatBytes, formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { readError } from "./parts"
import { homeWrite } from "./queries"
import { reasonText } from "./words"

// shortcut: mirrors Wrap up's Trash step file rows and kept-in-place notice (projects/wrap-up.tsx), kept local because a feature may not import another; move both into components/domain when they next change together.
/** Each file an item moves, with the copy a duplicate keeps. */
function trashRows(m: Messages, items: TrashCandidate[]): FileRow[] {
  return items.flatMap((item) =>
    item.files.map((f): FileRow => ({
      file: f.display,
      from: f.display,
      action: "trash",
      size: item.files.length > 0 ? Math.round(item.sizeBytes / item.files.length) : 0,
      status: item.kept ? { label: m.wrapup_keeps_copy({ name: item.kept.display }) } : undefined,
    })),
  )
}

/** The items a review refuses, each with why. */
function KeptNotice({ kept }: { kept: { path: string; reason: string }[] }) {
  const m = useMessages()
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

const GROUPS = ["rejected_frames", "duplicate_copies"] as const satisfies TrashGroup[]

const pickId = (group: TrashGroup, item: TrashCandidate) => `${group}:${item.id ?? item.files[0]?.display ?? ""}`

function groupTitle(m: Messages, offer: TrashGroupOffer | undefined, group: TrashGroup): string {
  const n = offer?.items.length ?? 0
  const size = formatBytes(offer?.sizeBytes ?? 0)
  if (group === "rejected_frames") return n > 0 ? m.wrapup_offer_rejected({ count: n, n: formatCount(n), size }) : m.wrapup_offer_rejected_none()
  return n > 0 ? m.wrapup_offer_duplicates({ count: n, n: formatCount(n), size }) : m.wrapup_offer_duplicates_none()
}

const isConflict = (result: ActionResult<unknown>) => !result.ok && result.failure.source === "library" && result.failure.error.code === "conflict"

export function LibraryCleanupDialog({ open, onOpenChange, onReport }: { open: boolean; onOpenChange: (open: boolean) => void; onReport: (report: LibraryCleanupReport) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const read = useQuery({ ...libraryQuery("libraryCleanupReview"), enabled: open })
  const review = read.data
  const [ticked, setTicked] = useState<string[]>([])
  // Ticks belong to the review they were made on: a new digest can give the same item other files, so it starts unticked.
  const [tickedDigest, setTickedDigest] = useState<string | undefined>(undefined)
  if (review?.digest !== tickedDigest) {
    setTickedDigest(review?.digest)
    setTicked([])
  }
  // The digest the library refused: Move to Trash waits for a new review rather than sending it again.
  const [refusedDigest, setRefusedDigest] = useState<string | null>(null)
  const offers = new Map((review?.groups ?? []).map((g) => [g.group, g]))
  const picks = GROUPS.flatMap((group) => (offers.get(group)?.items ?? []).map((item) => ({ key: pickId(group, item), group, item })))
  const chosen = picks.filter((p) => ticked.includes(p.key) && p.item.id !== null)
  const label = m.common_move_to_trash()
  const blocked = (reason: string): Action["unavailable"] => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  const unavailable: Action["unavailable"] = !review
    ? blocked(read.isError ? m.home_read_failed() : m.common_loading())
    : review.digest === refusedDigest
      ? blocked(m.library_cleanup_review_changed())
      : chosen.length === 0
        ? blocked(m.wrapup_nothing_to_trash())
        : undefined
  const run = async () => {
    if (!review) return undefined
    const digest = review.digest
    const selected: LibraryCleanupPick[] = chosen.map((p) => ({ group: p.group, id: p.item.id as string }))
    const result = await homeWrite(client, () => library.libraryCleanup({ digest, selected }))
    if (isConflict(result)) {
      setRefusedDigest(digest)
      await client.invalidateQueries({ queryKey: libraryKey("libraryCleanupReview") })
    } else if (result.ok) {
      setTicked([])
      await client.invalidateQueries({ queryKey: libraryKey("libraryCleanupReview") })
      onReport(result.data)
    }
    return result
  }
  const columns = (group: TrashGroup): Column<TrashCandidate>[] => [
    { id: "file", header: m.dialog_col_file(), cell: (c) => c.files[0]?.display ?? "–", sortValue: (c) => c.files[0]?.display ?? "", rowHeader: true, truncate: true },
    group === "rejected_frames"
      ? { id: "copies", header: m.wrapup_col_detail(), cell: (c) => m.wrapup_items({ count: c.files.length }), sortValue: (c) => c.files.length, align: "right" }
      : { id: "kept", header: m.dialog_col_status(), cell: (c) => (c.kept ? m.wrapup_keeps_copy({ name: c.kept.display }) : "–"), sortValue: (c) => c.kept?.display ?? "", truncate: true },
    { id: "size", header: m.dialog_col_size(), cell: (c) => formatBytes(c.sizeBytes), sortValue: (c) => c.sizeBytes, align: "right" },
  ]
  const refused = (review?.groups.flatMap((g) => g.refused) ?? []).map((r) => ({ path: r.path.display, reason: reasonText(m, r.reason.code) }))
  const files = chosen.reduce((n, p) => n + p.item.files.length, 0)
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} size="lg" title={m.library_cleanup_title()} confirm={{ id: "library-cleanup", label, kind: "destructive", unavailable, run }}>
      {refusedDigest !== null ? <Notice tone="warning" title={m.library_cleanup_review_changed()} /> : null}
      {read.error ? <ActionError message={readError(m, read.error)} onRetry={() => void read.refetch()} /> : null}
      {!review && !read.error ? <TableSkeleton rows={4} columns={3} label={m.common_loading()} /> : null}
      {review ? (
        <>
          {GROUPS.map((group) => {
            const offer = offers.get(group)
            const rows = offer?.items ?? []
            const keys = rows.map((item) => pickId(group, item))
            const title = groupTitle(m, offer, group)
            return (
              <Fragment key={group}>
                <p>{title}</p>
                <BoxTable
                  label={title}
                  rows={rows}
                  columns={columns(group)}
                  getRowId={(item) => pickId(group, item)}
                  selection={{
                    selected: ticked.filter((k) => keys.includes(k)),
                    onChange: (inGroup) => setTicked([...ticked.filter((k) => !keys.includes(k)), ...inGroup]),
                    rowLabel: (item) => item.files[0]?.display ?? "",
                    isSelectable: (item) => item.id !== null,
                  }}
                  empty={m.wrapup_nothing_to_trash()}
                />
              </Fragment>
            )
          })}
          <p>{m.wrapup_files_to_trash({ count: formatCount(files) })}</p>
          {chosen.length > 0 ? (
            <FileReview
              groups={GROUPS.flatMap((group) => {
                const offer = offers.get(group)
                const items = chosen.filter((p) => p.group === group).map((p) => p.item)
                return offer && items.length > 0 ? [{ label: groupTitle(m, { ...offer, items, sizeBytes: items.reduce((n, i) => n + i.sizeBytes, 0) }, group), rows: trashRows(m, items), defaultOpen: true }] : []
              })}
            />
          ) : null}
        </>
      ) : null}
      <KeptNotice kept={refused} />
    </FormDialog>
  )
}

/** A path's identity: its native encoding and bytes, which tell apart paths that display alike. */
const pathKey = (path: NativePathWire) => `${path.encoding}:${path.payload.join(",")}`

/** A settled library clean-up as the Sessions page's notice: what moved, and each item that stayed with why. */
export function useCleanupReport(report: LibraryCleanupReport | null, onDismiss: () => void): PageNotice | null {
  const m = useMessages()
  if (!report) return null
  const row = (outcome: string) => (r: TrashRefusal) => ({ key: pathKey(r.path), path: r.path.display, outcome: `${outcome} · ${reasonText(m, r.reason.code)}` })
  // A move whose record the catalog refused is still a move: one row, worded unrecorded.
  // Matched by native bytes: display text is lossy, so two files can display alike.
  const unrecorded = new Set(report.unrecorded.map((r) => pathKey(r.path)))
  const rows = [
    ...report.moved.map((p) => ({ key: pathKey(p), path: p.display, outcome: unrecorded.has(pathKey(p)) ? m.library_cleanup_unrecorded() : m.wrapup_cleanup_outcome_trashed() })),
    ...report.refused.map(row(m.wrapup_refused())),
    ...report.partial.map(row(m.library_cleanup_partial())),
    ...report.uncertain.map(row(m.library_cleanup_uncertain())),
    // The entry that took the path is out of place: its row names where it is now, by its native path.
    ...report.failed.map((r) => ({ key: pathKey(r.path), path: r.path.display, outcome: m.library_cleanup_not_put_back({ at: r.reason.nowAt?.display ?? r.reason.detail }) })),
  ]
  const stayed = report.refused.length + report.partial.length
  const unproven = report.uncertain.length
  const failed = report.failed.length
  // Display text can name two files alike: Reveal opens the entry by its native bytes.
  const stranded = report.failed.find((r) => r.reason.nowAt)?.reason.nowAt ?? null
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => r.path, sortValue: (r) => r.path, rowHeader: true, truncate: true },
    { id: "outcome", header: m.dialog_col_status(), cell: (r) => r.outcome, sortValue: (r) => r.outcome, truncate: true },
  ]
  const title =
    failed > 0
      ? m.library_cleanup_stopped({ failed, moved: report.moved.length, refused: stayed })
      : unproven > 0
        ? m.library_cleanup_done_unproven({ moved: report.moved.length, refused: stayed, unproven })
        : m.wrapup_trash_done({ moved: report.moved.length, refused: stayed })
  return {
    tone: failed + stayed + unproven + unrecorded.size > 0 ? "warning" : "info",
    title,
    detail: <BoxTable label={title} rows={rows} columns={columns} getRowId={(r) => `${r.key}:${r.outcome}`} />,
    actions: (
      <>
        {stranded ? <ActionButton action={{ id: "reveal-not-put-back", label: m.ds_reveal_location(), run: () => library.libraryReveal(stranded) }} /> : null}
        <ActionButton action={{ id: "dismiss-cleanup-report", label: m.verb_close(), run: onDismiss }} />
      </>
    ),
  }
}
