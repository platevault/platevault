/**
 * Sessions › Archive… (STO-FR-06, STO-FR-13, LIB-FR-17, STO-AC-29, J28): the
 * same core review Wrap up uses, for the sessions the user selected in the
 * Sessions list. The destination is any Active Captures location the library
 * lists, the Default preselected and named.
 *
 * - The review of the whole selection (`sessions_archive_review`) names each
 *   session's state: one an open Project holds stays, named with that
 *   Project, and can't be archived.
 * - The eligible sessions are reviewed on their own, because the library's
 *   digest covers exactly the sessions it reviewed. That plan is what the
 *   dialog lays out before Archive: each file's from and to path, the kept
 *   View links it repoints with their Project, and the destination's checks
 *   (path, connection, volume, free space against the bytes it moves).
 * - Archive sends that plan's sessions and digest (`sessions_archive`). A
 *   refused digest re-reads the review and keeps Archive unavailable until
 *   the new plan is on screen, so the user confirms the new plan, never the
 *   refused one again.
 * - A transfer that settles with files left where they were reports them
 *   (`onReport`), never closes as if every file moved.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, type ArchiveFile, type ArchiveMove, type ArchiveProgress, type ArchiveSessionOffer, type KeptViewLink, library, type NativePathWire } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import { FileTable } from "@/components/app/confirm-dialog"
import type { Action, Column, FileRow } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Notice, type PageNotice } from "@/components/app/feedback"
import { SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { LocationFreeSpace } from "@/components/domain/location-space"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { formatBytes } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { homeWrite } from "./queries"
import { reasonText } from "./words"

// shortcut: mirrors Wrap up's Archive step (projects/wrap-up.tsx), kept local so this PR leaves Wrap up untouched; move both into one module when they next change together.
/** A native path as the OS shows it. */
const pathText = (path: NativePathWire) => path.display

const movable = (s: ArchiveSessionOffer) => s.keptBy.length === 0 && s.hold === null && s.files.length > 0

function offerStatus(m: Messages, offer: ArchiveSessionOffer): string {
  if (offer.keptBy.length > 0) return m.wrapup_stays_used_by({ names: offer.keptBy.join(", ") })
  if (offer.hold) return reasonText(m, offer.hold.code)
  return offer.files.length === 0 ? m.wrapup_nothing_to_archive() : m.wrapup_moves()
}

const isConflict = (result: ActionResult<unknown>) => !result.ok && result.failure.source === "library" && result.failure.error.code === "conflict"

/** A session's own files, from and to, opened under its row (STO-FR-06). */
function sessionFiles(m: Messages, name: string, offer: ArchiveSessionOffer) {
  return <FileTable label={m.wrapup_archive_session_files({ session: name })} rows={offer.files.map((f): FileRow => ({ file: pathText(f.from), from: pathText(f.from), to: pathText(f.to), action: "move", size: f.sizeBytes }))} />
}

interface LinkRow {
  link: KeptViewLink
  file: ArchiveFile
  sessionId: string
}

export function ArchiveSessionsDialog({
  sessionIds,
  open,
  onOpenChange,
  onReport,
}: {
  sessionIds: string[]
  open: boolean
  onOpenChange: (open: boolean) => void
  /** A settled transfer that left files where they were: the page shows which, and why. */
  onReport: (progress: ArchiveProgress) => void
}) {
  const m = useMessages()
  const client = useQueryClient()
  const ids = [...sessionIds].sort()
  const names = useSessionSummaries(ids)
  const locations = useQuery({ ...libraryQuery("archiveDestinations"), enabled: open })
  const destinations = locations.data ?? []
  const [picked, setPicked] = useState("")
  // The digest the library refused: Archive waits for a new plan rather than sending it again.
  const [refused, setRefused] = useState<string | null>(null)
  // Until the user picks one, the Default is preselected (J28 S1a).
  const chosen = destinations.some((d) => d.location.id === picked) ? picked : (destinations.find((d) => d.isDefault)?.location.id ?? "")
  const target = destinations.find((d) => d.location.id === chosen)?.location
  const all = useQuery({ ...libraryQuery("sessionsArchiveReview", ids, chosen), enabled: open && chosen !== "" })
  const selection = chosen === "" ? undefined : all.data
  const eligible = (selection?.sessions.filter(movable).map((s) => s.sessionId) ?? []).sort()
  // Every selected session is eligible: the selection's review is the plan. Otherwise the eligible ones get their own.
  const whole = eligible.length === ids.length
  const planRead = useQuery({ ...libraryQuery("sessionsArchiveReview", eligible, chosen), enabled: open && eligible.length > 0 && !whole })
  const plan = eligible.length === 0 ? undefined : whole ? selection : planRead.data
  const planIds = (plan?.sessions.filter(movable).map((s) => s.sessionId) ?? []).sort()
  const reading = all.isFetching || (!whole && planRead.isFetching)
  // The plan still moves exactly the sessions the selection found eligible; otherwise it is being re-read.
  const matches = planIds.length === eligible.length && planIds.every((id, i) => id === eligible[i])
  const settledPlan = plan && matches ? plan : undefined
  // Both reads completed and disagree (a Project took a session in between): the user refreshes the whole selection.
  const drifted = !whole && !reading && planRead.data !== undefined && !matches
  const moves = settledPlan ? settledPlan.sessions.flatMap((s) => s.files) : []
  // The settled plan's sessions that move, with their files: the rows that open.
  const planned = new Map((settledPlan?.sessions ?? []).filter(movable).map((s) => [s.sessionId, s]))
  const bytes = moves.reduce((t, f) => t + f.sizeBytes, 0)
  const byAsset = new Map((settledPlan?.sessions ?? []).flatMap((s) => s.files.map((file) => [file.assetId, { file, sessionId: s.sessionId }] as const)))
  const links: LinkRow[] = (settledPlan?.links ?? []).flatMap((link) => {
    const found = byAsset.get(link.assetId)
    return found ? [{ link, ...found }] : []
  })
  const offline = target !== undefined && target.availability !== "available"
  const lowOnSpace = target?.freeBytes != null && target.freeBytes < bytes
  // The review names the destination's own refusal (unwritable, another volume at its path); sessions never carry it.
  const own = selection?.destinationRefusal ?? null
  const reason = offline ? m.wrapup_destination_not_online() : own ? reasonText(m, own.code) : null
  const refusal = target && reason ? m.wrapup_destination_refused({ name: target.name, reason }) : null
  const label = m.wrapup_archive_title()
  const blocked = (reason: string): Action["unavailable"] => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  const unavailable: Action["unavailable"] = !locations.data
    ? blocked(locations.isError ? m.home_read_failed() : m.common_loading())
    : destinations.length === 0
      ? blocked(m.wrapup_no_archive_location())
      : !selection
        ? blocked(all.isError ? m.home_read_failed() : m.common_loading())
        : eligible.length === 0
          ? blocked(m.wrapup_nothing_to_archive())
          : refusal
            ? blocked(refusal)
            : drifted
              ? blocked(m.sessions_archive_plan_drifted())
              : !settledPlan || reading
                ? blocked(planRead.isError ? m.home_read_failed() : m.common_loading())
                : settledPlan.digest === refused
                  ? blocked(m.sessions_archive_plan_changed())
                  : undefined
  // The later read's word on a session wins in the table, so a session a Project took shows its new holder.
  const latest = new Map((planRead.data?.sessions ?? []).map((s) => [s.sessionId, s]))
  const rows = (selection?.sessions ?? []).map((s) => (!whole && latest.get(s.sessionId)) || s)
  const refresh = () => client.invalidateQueries({ queryKey: libraryKey("sessionsArchiveReview") })
  const title = ids.length === 1 ? m.op_archive_title({ name: labelOf(m, names, ids[0] ?? "") }) : m.sessions_archive_title_count({ count: ids.length })
  const run = async () => {
    if (!settledPlan) return undefined
    const digest = settledPlan.digest
    const result = await homeWrite(client, () => library.sessionsArchive({ destination: settledPlan.destination, sessions: planIds, digest }))
    if (isConflict(result)) {
      setRefused(digest)
      await client.invalidateQueries({ queryKey: libraryKey("sessionsArchiveReview") })
    } else if (result.ok) {
      await client.invalidateQueries({ queryKey: libraryKey("sessionsArchiveReview") })
      if (result.data.moves.some((move) => move.outcome !== "archived")) onReport(result.data)
    }
    return result
  }
  // Until a session's name reads, or where two share one, its id names its row and its files.
  const sessionName = (id: string) => {
    const label = labelOf(m, names, id)
    return names.has(id) && (settledPlan?.sessions ?? []).filter((s) => labelOf(m, names, s.sessionId) === label).length === 1 ? label : `${label} · ${id.slice(0, 8)}`
  }
  const sessionColumns: Column<ArchiveSessionOffer>[] = [
    { id: "session", header: m.project_col_session(), cell: (s) => labelOf(m, names, s.sessionId), sortValue: (s) => labelOf(m, names, s.sessionId), rowHeader: true, truncate: true },
    { id: "files", header: m.wrapup_col_detail(), cell: (s) => m.wrapup_items({ count: s.files.length }), sortValue: (s) => s.files.length, align: "right" },
    { id: "size", header: m.dialog_col_size(), cell: (s) => formatBytes(s.files.reduce((t, f) => t + f.sizeBytes, 0)), sortValue: (s) => s.files.reduce((t, f) => t + f.sizeBytes, 0), align: "right" },
    { id: "status", header: m.dialog_col_status(), cell: (s) => offerStatus(m, s), sortValue: (s) => offerStatus(m, s), truncate: true },
  ]
  const linkColumns: Column<LinkRow>[] = [
    { id: "link", header: m.wrapup_cleanup_link(), cell: (r) => pathText(r.link.link), sortValue: (r) => pathText(r.link.link), rowHeader: true, truncate: true },
    { id: "project", header: m.project_noun(), cell: (r) => r.link.project, sortValue: (r) => r.link.project, truncate: true },
    { id: "session", header: m.project_col_session(), cell: (r) => labelOf(m, names, r.sessionId), sortValue: (r) => labelOf(m, names, r.sessionId), truncate: true },
    { id: "current", header: m.wrapup_link_current(), cell: (r) => pathText(r.file.from), sortValue: (r) => pathText(r.file.from), truncate: true },
    { id: "proposed", header: m.wrapup_link_proposed(), cell: (r) => pathText(r.file.to), sortValue: (r) => pathText(r.file.to), truncate: true },
  ]
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      size="lg"
      title={title}
      confirm={{ id: "archive-session", label, kind: "primary", unavailable, run }}
    >
      <SelectField
        label={m.wrapup_destination()}
        value={chosen}
        options={[{ value: "", label: destinations.length === 0 ? m.wrapup_no_archive_location() : m.wrapup_choose_destination() }, ...destinations.map((d) => ({ value: d.location.id, label: d.isDefault ? m.wrapup_destination_default({ name: d.location.name }) : d.location.name }))]}
        onChange={(value) => {
          setPicked(value)
          setRefused(null)
        }}
        disabled={destinations.length === 0}
      />
      {locations.isError ? <Notice tone="warning" title={m.home_read_failed()} /> : null}
      {locations.data && destinations.length === 0 ? <Notice tone="warning" title={m.wrapup_no_archive_location()} /> : null}
      {refusal ? <Notice tone="warning" title={refusal} /> : null}
      {refused !== null ? <Notice tone="warning" title={m.sessions_archive_plan_changed()} /> : null}
      {drifted ? (
        <Notice tone="warning" title={m.sessions_archive_plan_drifted_title()} actions={<ActionButton action={{ id: "refresh-archive-plan", label: m.sessions_archive_refresh(), run: refresh }} />}>
          {m.sessions_archive_plan_drifted()}
        </Notice>
      ) : null}
      {target ? (
        <KeyValueList
          items={[
            { label: m.location_path(), value: pathText(target.path), mono: true },
            { label: m.location_availability(), value: target.availability === "available" ? m.status_online() : m.wrapup_destination_not_online() },
            { label: m.location_volume(), value: [target.identity.volume.filesystem, target.identity.volume.stableId].filter(Boolean).join(" · ") || m.status_unknown(), mono: true },
            { label: m.location_col_free(), value: <LocationFreeSpace location={target} /> },
            { label: m.dialog_col_size(), value: formatBytes(bytes) },
          ]}
        />
      ) : null}
      {lowOnSpace ? <Notice tone="warning" title={m.sessions_archive_low_space()} /> : null}
      {all.isError || planRead.isError ? <Notice tone="warning" title={m.home_read_failed()} /> : null}
      {selection ? (
        <BoxTable
          label={m.wrapup_archive_title()}
          rows={rows}
          columns={sessionColumns}
          getRowId={(s) => s.sessionId}
          rowLabel={(s) => sessionName(s.sessionId)}
          // Only what the plan moves opens: a session it leaves stays closed, with why in Status.
          expand={{
            render: (s) => sessionFiles(m, sessionName(s.sessionId), planned.get(s.sessionId) ?? s),
            isExpandable: (s) => (planned.get(s.sessionId)?.files.length ?? 0) > 0,
            defaultExpanded: rows.map((s) => s.sessionId),
          }}
          empty={m.wrapup_nothing_to_archive()}
        />
      ) : null}
      {links.length > 0 ? <BoxTable label={m.wrapup_link_updates()} rows={links} columns={linkColumns} getRowId={(r) => `${r.link.projectId}:${r.link.generation}:${r.link.seq}`} /> : null}
    </FormDialog>
  )
}

/** A settled Sessions › Archive that left files where they were, as the Sessions page's notice: each file, and why it stayed (STO-FR-07). */
export function useArchiveReport(report: ArchiveProgress | null, onDismiss: () => void): PageNotice | null {
  const m = useMessages()
  const moves = report?.moves ?? []
  const names = useSessionSummaries([...new Set(moves.map((move) => move.sessionId))])
  if (!report) return null
  const stayed = moves.filter((move) => move.outcome !== "archived")
  const outcome = (move: ArchiveMove) =>
    move.reason ? reasonText(m, move.reason.code) : move.outcome === "source_retained" ? m.wrapup_move_kept() : move.outcome === null ? m.wrapup_move_pending() : m.status_unknown()
  const columns: Column<ArchiveMove>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (move) => pathText(move.file.from), sortValue: (move) => pathText(move.file.from), rowHeader: true, truncate: true },
    { id: "session", header: m.project_col_session(), cell: (move) => labelOf(m, names, move.sessionId), sortValue: (move) => labelOf(m, names, move.sessionId), truncate: true },
    { id: "outcome", header: m.dialog_col_status(), cell: outcome, sortValue: outcome, truncate: true },
  ]
  return {
    tone: "warning",
    title: m.sessions_archive_some_stayed({ count: stayed.length }),
    detail: <BoxTable label={m.wrapup_archive_moves()} rows={stayed} columns={columns} getRowId={(move) => String(move.seq)} />,
    actions: <ActionButton action={{ id: "dismiss-archive-report", label: m.verb_close(), run: onDismiss }} />,
  }
}
