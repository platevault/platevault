/**
 * One held session's logical frames (066 VSEL-FR-10/15, J25 S7c/d): each
 * light with the Project's decision for it, so single frames can be left out,
 * restored to the Library's quality, or used though Unusable. A choice is
 * staged in the dialog and saved only on Confirm: one write per choice naming
 * only its capture keys; Cancel writes nothing. The Library's own quality, the
 * files and other Projects are untouched.
 */
import { useQuery } from "@tanstack/react-query"
import { useState } from "react"
import type { ActionResult, Availability, CaptureInclusion, HeldFrame, ProjectCapture_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { DataTable } from "@/components/app/data-table"
import { FormDialog } from "@/components/app/form-dialog"
import { formatCount, formatDateTime } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { availabilityBadge } from "./session-picker"
import { type FrameDecision, frameDecision, type LiveQuality } from "./sessions-tab-count"
import { pathText } from "@/lib/path-text"

export type FrameChoice = "exclude" | "include" | "follow_library"
/** Saves each batch in order, one write per batch; `onSaved` hears each batch that landed, so a later failure never hides it. */
export type SetFrameChoices = (batches: { captureKeys: string[]; choice: FrameChoice }[], onSaved: (captureKeys: string[], choice: FrameChoice) => void) => Promise<ActionResult<unknown>>

const CHOICES: readonly FrameChoice[] = ["exclude", "include", "follow_library"]

/** The inclusion a choice stores; following the Library is decided by its quality, like a light added Usable. */
function inclusionOf(choice: FrameChoice): CaptureInclusion {
  return choice === "exclude" ? { state: "excluded", basis: "user" } : choice === "include" ? { state: "included", basis: "explicit" } : { state: "included", basis: "usable" }
}

/** The Project's own choice overrides the Library: a user exclusion or a use of an Unusable light. */
export const overrides = (inclusion: CaptureInclusion) => inclusion.basis === "user" || inclusion.basis === "explicit"

/** Whether `choice` changes what the Project stores for this light. */
function changes(inclusion: CaptureInclusion, choice: FrameChoice): boolean {
  if (choice === "follow_library") return overrides(inclusion)
  const next = inclusionOf(choice)
  return inclusion.state !== next.state || inclusion.basis !== next.basis
}

/** The lights whose every held copy went to the OS Trash (LIB-FR-18): they stay listed, marked Trashed, and count nowhere (VSEL-AC-25). */
export function trashedCaptureKeys(captures: readonly ProjectCapture_Serialize[], heldFrames: readonly HeldFrame[]): Set<string> {
  const trashed = new Set(heldFrames.filter((h) => h.state === "trashed").map((h) => h.assetId))
  return new Set(captures.filter((c) => c.copies.length > 0 && c.copies.every((copy) => trashed.has(copy.assetId))).map((c) => c.captureKey))
}

interface FrameRow {
  capture: ProjectCapture_Serialize
  decision: FrameDecision
  /** Every copy is in the OS Trash. */
  trashed: boolean
  inclusion: CaptureInclusion
  name: string
  /** The paths of the light's other physical copies (VSEL-AC-15). */
  others: string[]
  at: string | null
  availability: Availability | null
}

export function decisionWord(m: Messages, decision: FrameDecision): string {
  return decision === "included" ? m.project_frame_state_included() : decision === "user" ? m.import_phase_excluded() : decision === "unusable" ? m.project_frame_state_unusable() : m.project_frame_state_other()
}

export function HeldCaptures({ projectName, sessionId, sessionLabel, captures, heldFrames, live, locked, setFrames, initial, onClose }: { projectName: string; sessionId: string; sessionLabel: string; captures: readonly ProjectCapture_Serialize[]; heldFrames: readonly HeldFrame[]; live: ((capture: ProjectCapture_Serialize) => LiveQuality) | undefined; locked: boolean; setFrames: SetFrameChoices; initial?: ReadonlyMap<string, FrameChoice>; onClose: () => void }) {
  const m = useMessages()
  const detail = useQuery(libraryQuery("librarySession", sessionId)).data?.detail
  const gone = trashedCaptureKeys(captures, heldFrames)
  const [selected, setSelected] = useState<string[]>([])
  // Staged choices by capture key; one counts only while it changes what the Project stores.
  const [staged, setStaged] = useState<ReadonlyMap<string, FrameChoice>>(initial ?? new Map())
  // Choices a partly failed Confirm already saved: shown as stored, never sent again.
  const [saved, setSaved] = useState<ReadonlyMap<string, FrameChoice>>(new Map())
  const pending = captures.flatMap((c) => {
    const choice = staged.get(c.captureKey)
    return choice && !saved.has(c.captureKey) && changes(c.inclusion, choice) ? [{ key: c.captureKey, choice }] : []
  })
  const rows: FrameRow[] = captures.map((capture) => {
    const asset = detail?.assets.find((a) => capture.copies.some((c) => c.assetId === a.id))
    const others = (detail?.assets ?? []).filter((a) => a !== asset && capture.copies.some((c) => c.assetId === a.id)).map((a) => pathText(a.relativePath))
    const choice = pending.find((p) => p.key === capture.captureKey)?.choice ?? saved.get(capture.captureKey)
    const inclusion = choice ? inclusionOf(choice) : capture.inclusion
    return { capture, inclusion, trashed: gone.has(capture.captureKey), decision: frameDecision({ ...capture, inclusion }, live?.(capture)), name: asset ? pathText(asset.relativePath) : capture.captureKey, others, at: asset?.effective.dateObs ?? null, availability: asset?.availability ?? null }
  })
  const keyOf = (r: FrameRow) => r.capture.captureKey
  const columns: Column<FrameRow>[] = [
    { id: "frame", header: m.project_frames_col_frame(), cell: (r) => r.name, sortValue: (r) => r.name, rowHeader: true, truncate: true },
    { id: "other-copy", header: m.project_frames_col_other_copy(), cell: (r) => (r.others.length > 0 ? r.others.join(", ") : "–"), sortValue: (r) => r.others.join(", "), truncate: true },
    { id: "state", header: m.home_column_state(), cell: (r) => (r.trashed ? m.status_trashed() : decisionWord(m, r.decision)), sortValue: (r) => (r.trashed ? "trashed" : r.decision) },
    { id: "availability", header: m.session_column_availability(), cell: (r) => (r.availability ? availabilityBadge(r.availability) : "–"), sortValue: (r) => r.availability ?? "" },
    { id: "observed", header: m.coverage_captured(), cell: (r) => (r.at ? formatDateTime(r.at) : "–"), sortValue: (r) => r.at ?? "" },
  ]
  const keys = (ids: string[], keep: (r: FrameRow) => boolean) => rows.filter((r) => ids.includes(keyOf(r)) && !r.trashed && keep(r)).map(keyOf)
  const none = (action: string) => ({ action: m.actions_blocked({ action }), reason: m.project_frames_count({ count: 0, n: formatCount(0) }), blockers: [] })
  const act = (id: string, label: string, ids: string[], keep: (r: FrameRow) => boolean, choice: FrameChoice): MenuItem => {
    const target = keys(ids, keep)
    return {
      id,
      label,
      unavailable: target.length === 0 ? none(label) : undefined,
      run: () => {
        setStaged((before) => new Map([...before, ...target.map((k) => [k, choice] as const)]))
        setSaved((before) => new Map([...before].filter(([k]) => !target.includes(k))))
        setSelected([])
      },
    }
  }
  const menu = (ids: string[]): MenuItem[] =>
    locked
      ? []
      : [
          act("exclude-frames", m.project_leave_out_frames(), ids, (r) => r.decision !== "user", "exclude"),
          act("follow-library", m.project_follow_library(), ids, (r) => overrides(r.inclusion), "follow_library"),
          act("include-unusable", m.project_use_unusable(), ids, (r) => r.decision === "unusable", "include"),
        ]
  const confirm: Action = {
    id: "confirm-frames",
    label: m.verb_confirm(),
    kind: "primary",
    unavailable: locked || pending.length === 0 ? none(m.verb_confirm()) : undefined,
    run: () =>
      setFrames(
        CHOICES.map((choice) => ({ choice, captureKeys: pending.filter((p) => p.choice === choice).map((p) => p.key) })).filter((b) => b.captureKeys.length > 0),
        (keys, choice) => setSaved((before) => new Map([...before, ...keys.map((k) => [k, choice] as const)])),
      ),
  }
  const savedCount = saved.size
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.project_frames_title({ name: sessionLabel })} size="lg" confirm={confirm}>
      {savedCount > 0 && pending.length > 0 ? (
        <p role="status">
          {m.project_frames_partial({ saved: m.project_frames_count({ count: savedCount, n: formatCount(savedCount) }), remaining: m.project_frames_count({ count: pending.length, n: formatCount(pending.length) }) })}
        </p>
      ) : null}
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
