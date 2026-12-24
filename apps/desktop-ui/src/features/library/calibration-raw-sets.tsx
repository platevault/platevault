/**
 * Calibration › Raw sets (J36; CAL-FR-27; astro_plan-pq6ad): each raw
 * calibration set's process and what became of its raw frames. A set whose
 * raws wait for review, or only partly went, offers Trash raws. The offer
 * is read from `calibration_raws_retirement`: a blocker no confirmation
 * clears keeps the action off and names itself, and one the user may confirm
 * is listed in the confirmation. Confirm then runs at the revision that was
 * read, so the confirmation covers exactly the blockers shown; a read that
 * moved since is shown again and nothing is written. The library moves each
 * frame to the OS Trash after re-verifying it, so a partial result names
 * how many stayed.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { Layers } from "lucide-react"
import { type ActionResult, type CalibrationInputSummary_Serialize, type CalibrationProcess, type ErrorResponse, type InputKind, library, type RawsOutcome, type RawsRetirement, type RetirementBlocker } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column } from "@/components/app/contracts"
import { EmptyState, type PageNotice } from "@/components/app/feedback"
import { ListPage } from "@/components/templates/list-page"
import type { PageViews } from "@/components/templates/parts"
import { formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { processActions, processState, processStatusText, processStepsText, StackDialog } from "./calibration-process"
import { readError } from "./parts"
import { allRawSetInputsQuery, homeWrite, invalidateLibraryReads } from "./queries"

/** What the confirmation's fresh read found that it had not shown: reviewed in the dialog, then confirmed again. */
const CHANGED_ELSEWHERE: ErrorResponse = { code: "conflict", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }

export function kindLabel(m: Messages, kind: InputKind): string {
  return kind === "dark" ? m.calibration_kind_dark() : kind === "flat" ? m.calibration_kind_flat() : m.calibration_kind_bias()
}

function rawsLabel(m: Messages, raws: RawsOutcome | null): string {
  switch (raws) {
    case "kept":
      return m.calibration_raws_kept()
    case "pending_review":
      return m.calibration_raws_pending()
    case "trashed":
      return m.calibration_raws_trashed()
    case "partial":
      return m.calibration_raws_partial()
    default:
      return m.calibration_raws_in_place()
  }
}

function blockerText(m: Messages, blocker: RetirementBlocker): string {
  switch (blocker.block) {
    case "not_registered":
      return m.calibration_block_not_registered()
    case "no_handed_raws":
      return m.calibration_block_no_handed_raws()
    case "kind_not_in_header":
      return m.calibration_block_kind_not_in_header()
    case "count_unknown":
      return m.calibration_block_count_unknown()
    case "count_differs":
      return m.calibration_block_count_differs()
    case "value_unknown":
      return m.calibration_block_value_unknown({ field: blocker.field ?? "" })
  }
}

const filterOf = (row?: CalibrationInputSummary_Serialize) => row?.evidence.values.filter?.value ?? row?.group.channel ?? ""
const nightOf = (row?: CalibrationInputSummary_Serialize) => row?.evidence.values.night?.value ?? ""

/** The sets offering Trash raws: the raws wait for review, or an earlier Trash left some. */
const offersTrash = (process: CalibrationProcess) => process.raws === "pending_review" || process.raws === "partial"

export function RawSetsPage({ views, toStackOnly = false }: { views: PageViews; toStackOnly?: boolean }) {
  const m = useMessages()
  const client = useQueryClient()
  const processes = useQuery(libraryQuery("calibrationProcesses"))
  // The raw set each process belongs to names its camera, filter and night; a failed read leaves those cells blank.
  const rawSets = useQuery(allRawSetInputsQuery(client))
  const setOf = new Map<string, CalibrationInputSummary_Serialize>((rawSets.data ?? []).flatMap((row) => (row.input.form === "raw_set" ? [[row.input.sessionId, row] as const] : [])))
  const rows = (processes.data ?? []).filter((p) => !toStackOnly || processState(p) === "to_stack")
  const eligible = rows.filter(offersTrash)
  const reads = useQueries({ queries: eligible.map((row) => libraryQuery("calibrationRawsRetirement", row.id)) })
  const retirementOf = new Map<string, { read?: RawsRetirement; error: unknown }>(eligible.map((row, i) => [row.id, { read: reads[i]?.data, error: reads[i]?.error }]))
  const [notice, setNotice] = useState<PageNotice | null>(null)
  const [stackFor, setStackFor] = useState<string | null>(null)
  const stackRow = rows.find((r) => r.id === stackFor)
  const write = (call: () => Promise<ActionResult<unknown>>) => homeWrite(client, call)
  const process = (row: CalibrationProcess) => processActions(m, row, write, () => setStackFor(row.id))
  const trash = (row: CalibrationProcess): Action | null => {
    const step = process(row).primary
    if (step) return step
    if (!offersTrash(row)) return null
    const label = m.calibration_trash_raws()
    const found = retirementOf.get(row.id)
    const read = found?.read
    if (!read) return { id: `trash-raws-${row.id}`, label, run: async () => ({ ok: false, failure: { source: "library", command: "calibrationRawsRetirement", error: CHANGED_ELSEWHERE } }), unavailable: { action: label, reason: found?.error ? readError(m, found.error) : m.common_loading(), blockers: [] } }
    const hard = read.blockers.filter((b) => !b.confirmable)
    const soft = read.blockers.filter((b) => b.confirmable)
    return {
      id: `trash-raws-${row.id}`,
      label,
      unavailable: hard.length ? { action: label, reason: m.calibration_trash_raws_held(), blockers: hard.map((b) => ({ label: blockerText(m, b) })) } : undefined,
      confirm: {
        title: m.calibration_trash_raws_title({ kind: kindLabel(m, row.kind) }),
        summary: () => (soft.length ? m.calibration_trash_raws_confirm({ count: formatCount(read.handed), reasons: soft.map((b) => blockerText(m, b)).join("; ") }) : m.calibration_trash_raws_clear({ count: formatCount(read.handed) })),
        confirm: { label, kind: "destructive" },
      },
      run: async (): Promise<ActionResult<unknown>> => {
        // Read again now: a set whose blockers or revision moved since the dialog opened is shown again, never written.
        const fresh = await client.fetchQuery({ ...libraryQuery("calibrationRawsRetirement", row.id), staleTime: 0 })
        if (fresh.revision !== read.revision) {
          await invalidateLibraryReads(client)
          return { ok: false, failure: { source: "library", command: "calibrationRawsRetirement", error: CHANGED_ELSEWHERE } }
        }
        const result = await homeWrite(client, () => library.calibrationTrashRaws(row.id, read.revision, soft.length > 0))
        if (!result.ok) await invalidateLibraryReads(client)
        setNotice(result.ok && result.data.remaining.length ? { tone: "warning", title: m.calibration_trash_raws_partial_notice({ moved: formatCount(result.data.moved), left: formatCount(result.data.remaining.length) }) } : null)
        return result
      },
    }
  }
  const columns: Column<CalibrationProcess>[] = [
    { id: "kind", header: m.calibration_column_kind(), rowHeader: true, sortValue: (r) => r.kind, cell: (r) => kindLabel(m, r.kind) },
    { id: "state", header: m.calibration_state(), sortValue: (r) => processStatusText(m, r), cell: (r) => processStatusText(m, r) },
    { id: "steps", header: m.calibration_steps(), sortValue: (r) => processStepsText(m, r), cell: (r) => processStepsText(m, r) },
    { id: "camera", header: m.calibration_key_camera(), sortValue: (r) => setOf.get(r.sessionId)?.group.camera ?? "", cell: (r) => setOf.get(r.sessionId)?.group.camera ?? "–" },
    { id: "filter", header: m.session_filter(), sortValue: (r) => filterOf(setOf.get(r.sessionId)), cell: (r) => filterOf(setOf.get(r.sessionId)) || "–" },
    { id: "night", header: m.tonight_night(), sortValue: (r) => nightOf(setOf.get(r.sessionId)), cell: (r) => { const night = nightOf(setOf.get(r.sessionId)); return night ? formatNight(night) : "–" } },
    { id: "frames", header: m.calibration_frames(), align: "right", sortValue: (r) => retirementOf.get(r.id)?.read?.handed ?? 0, cell: (r) => { const handed = retirementOf.get(r.id)?.read?.handed; return handed === undefined ? "–" : formatCount(handed) } },
    { id: "raws", header: m.settings_raw_frames(), sortValue: (r) => rawsLabel(m, r.raws), cell: (r) => rawsLabel(m, r.raws) },
  ]
  return (
    <>
    <ListPage
      title={m.nav_calibration()}
      notice={notice ?? (processes.error ? { tone: "warning", title: readError(m, processes.error) } : null)}
      views={views}
      table={{
        label: m.calibration_raw_sets(),
        rows,
        columns,
        columnsId: "calibration-raw-sets",
        getRowId: (r) => r.id,
        rowLabel: (r) => kindLabel(m, r.kind),
        primaryRowAction: trash,
        rowActions: (r) => process(r).more,
        loading: processes.isPending,
        error: processes.error ? { message: readError(m, processes.error), onRetry: () => void processes.refetch() } : undefined,
        toolbar: { matchCount: rows.length },
        empty: <EmptyState icon={Layers} title={m.calibration_no_raw_sets()} action={null} />,
      }}
    />
    {stackRow ? <StackDialog key={stackRow.id} process={stackRow} kind={kindLabel(m, stackRow.kind)} onClose={() => setStackFor(null)} /> : null}
    </>
  )
}
