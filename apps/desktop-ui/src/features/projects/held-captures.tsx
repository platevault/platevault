/**
 * One held session's logical frames (066 VSEL-FR-10/15, J25 S7c/d): each
 * light with the Project's decision for it, so single frames can be left out,
 * restored to the Library's quality, or used though Unusable. Every write names
 * only the ticked capture keys; the Library's own quality, the files and other
 * Projects are untouched.
 */
import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import type { ActionResult, Availability, ProjectCapture_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { DataTable } from "@/components/app/data-table"
import { FormDialog } from "@/components/app/form-dialog"
import { formatCount, formatDateTime } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { availabilityBadge } from "./session-picker"
import type { FrameDecision } from "./sessions-tab-count"

export type SetFrames = (captureKeys: string[], choice: "exclude" | "include" | "follow_library") => Promise<ActionResult<unknown>>

interface FrameRow {
  capture: ProjectCapture_Serialize
  decision: FrameDecision
  name: string
  at: string | null
  availability: Availability | null
}

export function decisionWord(m: Messages, decision: FrameDecision): string {
  return decision === "included" ? m.project_frame_state_included() : decision === "user" ? m.import_phase_excluded() : decision === "unusable" ? m.project_frame_state_unusable() : m.project_frame_state_other()
}

export function HeldCaptures({ projectName, sessionId, sessionLabel, captures, decisions, locked, setFrames, onClose }: { projectName: string; sessionId: string; sessionLabel: string; captures: readonly ProjectCapture_Serialize[]; decisions: readonly FrameDecision[]; locked: boolean; setFrames: SetFrames; onClose: () => void }) {
  const m = useMessages()
  const detail = useQuery(libraryQuery("librarySession", sessionId)).data?.detail
  const [selected, setSelected] = useState<string[]>([])
  const rows: FrameRow[] = captures.map((capture, i) => {
    const asset = detail?.assets.find((a) => capture.copies.some((c) => c.assetId === a.id))
    return { capture, decision: decisions[i]!, name: asset?.relativePath.display ?? capture.captureKey, at: asset?.lastObservedAt ?? null, availability: asset?.availability ?? null }
  })
  const keyOf = (r: FrameRow) => r.capture.captureKey
  const columns: Column<FrameRow>[] = [
    { id: "frame", header: m.project_frames_col_frame(), cell: (r) => r.name, sortValue: (r) => r.name, rowHeader: true, truncate: true },
    { id: "state", header: m.home_column_state(), cell: (r) => decisionWord(m, r.decision), sortValue: (r) => r.decision },
    { id: "availability", header: m.session_column_availability(), cell: (r) => (r.availability ? availabilityBadge(r.availability) : "–"), sortValue: (r) => r.availability ?? "" },
    { id: "observed", header: m.coverage_captured(), cell: (r) => (r.at ? formatDateTime(r.at) : "–"), sortValue: (r) => r.at ?? "" },
  ]
  const keys = (ids: string[], keep: (d: FrameDecision) => boolean) => rows.filter((r) => ids.includes(keyOf(r)) && keep(r.decision)).map(keyOf)
  const act = (id: string, label: string, ids: string[], keep: (d: FrameDecision) => boolean, choice: "exclude" | "include" | "follow_library"): MenuItem => {
    const target = keys(ids, keep)
    return {
      id,
      label,
      unavailable: target.length === 0 ? { action: m.actions_blocked({ action: label }), reason: m.project_frames_count({ count: 0, n: formatCount(0) }), blockers: [] } : undefined,
      run: async () => {
        const result = await setFrames(target, choice)
        if (result.ok) setSelected([])
        return result
      },
    }
  }
  const menu = (ids: string[]): MenuItem[] =>
    locked
      ? []
      : [
          act("exclude-frames", m.project_leave_out_frames(), ids, (d) => d !== "user", "exclude"),
          act("follow-library", m.project_follow_library(), ids, (d) => d === "user", "follow_library"),
          act("include-unusable", m.project_use_unusable(), ids, (d) => d === "unusable", "include"),
        ]
  const close: Action = { id: "close-frames", label: m.verb_close(), kind: "primary", run: onClose }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_frames_title({ name: sessionLabel })} size="lg" confirm={close}>
      <DataTable
        label={m.project_frames_title({ name: `${sessionLabel} · ${projectName}` })}
        rows={rows}
        columns={columns}
        getRowId={keyOf}
        rowLabel={(r) => r.name}
        rowActions={(r) => menu([keyOf(r)])}
        selection={locked ? undefined : { selected, onChange: setSelected, rowLabel: (r) => r.name, countLabel: (count) => m.project_frames_selected({ count }) }}
        batchActions={menu}
        empty={m.project_no_sessions()}
      />
    </FormDialog>
  )
}
