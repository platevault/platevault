/**
 * Import's Review step (STO-IMP-FR-02 to STO-IMP-FR-05, LIB-FR-24): the
 * library's preview of one import, at its revision. Nothing is written
 * until Import starts.
 *
 * - Destinations: per role, the location the items go to with their count
 *   and bytes, the volume's free space and whether it can be written; a
 *   role with several locations offers Use location.
 * - Sessions: the lights' sessions as intake will form them, each filed
 *   under its Target (or Unclassified), with Merge framings over two or
 *   more and Re-split on a merged one.
 * - Files: every file with its type, where it goes and why one is held:
 *   Unclassified until typed (Type as), still being written, blocked by a
 *   collision or a missing location, or left out by the user.
 * - Duplicates: what each skipped file matches, by SHA-256.
 * - Copy or Move, each with its effect, then Import N frames.
 *
 * Every choice names the revision the user saw; a stale one is refused as
 * `conflict`, the import reads again, and the choice is not applied. The
 * mode the user picked is local until Import starts, so a refused start
 * keeps it.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { FolderPlus } from "lucide-react"
import { useState } from "react"
import { type ActionResult, type ImportCalibrationInput_Serialize, type ImportCameraOption, type ImportDestination, type ImportItem, type ImportKindReview_Serialize, type ImportMode, type ImportOperation_Serialize, type ImportSession_Serialize, type InputKind, library, type NamingFrameType } from "@/api/ipc"
import { useAddFilter, useAddPrerequisite } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { ActionBar, ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { Notice } from "@/components/app/feedback"
import { SegmentedField } from "@/components/app/fields"
import { Section } from "@/components/app/page"
import { failureMessage } from "@/components/app/run-result"
import { StatusBadge } from "@/components/app/status"
import { formatBytes, formatCount, formatExposure, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { importWrite } from "./queries"
import { SplitLimitsFields, useSplitDraft } from "./import-split-limits"
import { blockText, duplicateText, folderName, frameTypeText, itemType, leftOutText, phaseText } from "./words"
import { nameText, pathText } from "@/lib/path-text"

/** A Ready dark or bias the library cannot tie to one camera: Start refuses it until the user picks (LIB-FR-26). */
const needsCamera = (i: ImportItem) => !i.excluded && i.phase === "ready" && i.camera != null && i.camera.chosen === null

const TYPES: NamingFrameType[] = ["light", "flat", "dark", "bias", "master_flat", "master_dark", "master_bias"]

/** Import N frames, with every destination in its confirm; unavailable while nothing is Ready or the source is away. */
export function startAction(m: Messages, op: ImportOperation_Serialize, mode: ImportMode, run: () => Promise<unknown> | unknown): Action {
  const ready = op.summary.ready
  const label = m.import_import_frames({ count: ready, frames: formatCount(ready) })
  const blocked = (reason: string) => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  const unavailable = op.sourceAvailability !== "available" ? blocked(m.import_source_offline()) : ready === 0 ? blocked(m.import_nothing_to_import()) : undefined
  const chosen = op.destinations.filter((d) => d.chosen && d.items > 0)
  const bytes = chosen.reduce((sum, d) => sum + d.bytes, 0)
  return {
    id: "start-import",
    label,
    unavailable,
    confirm: {
      title: m.import_import_frames_title({ count: ready, frames: formatCount(ready) }),
      summary: [m.import_copies_into({ size: formatBytes(bytes), locations: chosen.map((d) => d.name).join(", ") }), ...(mode === "move" ? [m.import_move_trashes_sources({ count: formatCount(ready) })] : [])].join(" · "),
      confirm: { label: mode === "move" ? m.import_move() : m.import_copy(), kind: "primary" },
    },
    run: run as Action["run"],
  }
}

/** Runs a recheck as one hashing pass, so the dialog shows its progress. */
type Track = <T>(call: () => Promise<T>) => Promise<T>

export function ReviewStep({ op, mode, onMode, editable, track = (call) => call() }: { op: ImportOperation_Serialize; mode: ImportMode; onMode: (mode: ImportMode) => void; editable: boolean; track?: Track }) {
  const m = useMessages()
  const client = useQueryClient()
  const navigate = useNavigate()
  const AddCamera = useAddPrerequisite("camera")
  const write = <T,>(call: () => Promise<ActionResult<T>>) => importWrite(client, op.id, call)
  const recheck = () => write(() => track(() => library.importRecheck(op.id, op.revision)))
  const locationName = (id: string) => op.destinations.find((d) => d.locationId === id)?.name ?? "–"
  const s = op.summary
  const noCameraSaved = op.items.some((i) => needsCamera(i) && i.camera!.choices.length === 0)
  // STO-IMP-FR-02: a missing Calibration location blocks only the calibration items; register one here and the preview rechecks.
  const needsCalibration = op.items.some((i) => i.block?.kind === "missing_role" && i.block.role === "calibration")
  const addCalibration: Action = {
    id: "add-calibration-location",
    label: m.location_role_calibration_add(),
    icon: FolderPlus,
    opensDialog: true,
    run: async () => {
      const picked = await library.libraryPickFolder()
      if (!picked.ok || !picked.data) return picked
      const registered = await library.libraryRegisterLocation(picked.data, folderName(picked.data), "calibration")
      if (!registered.ok) return registered
      await client.invalidateQueries({ queryKey: ["library"] })
      return recheck()
    },
  }
  return (
    <>
      {op.sourceAvailability !== "available" ? <Notice tone="offline" title={m.import_source_disconnected({ name: pathText(op.sourcePath) })} /> : null}
      <Section
        title={m.import_preview()}
        actions={editable ? <ActionBar actions={[{ id: "recheck", label: m.apps_check_again(), run: recheck }]} /> : undefined}
      >
        <KeyValueList
          columns={2}
          items={[
            { label: m.import_phase_ready(), value: formatCount(s.ready) },
            { label: m.import_duplicates(), value: formatCount(s.duplicates) },
            { label: m.import_type_unclassified(), value: formatCount(s.unclassified) },
            { label: m.import_phase_settling(), value: formatCount(s.settling) },
            { label: m.import_held(), value: formatCount(s.blocked) },
            { label: m.import_phase_excluded(), value: formatCount(s.excluded) },
          ]}
        />
      </Section>
      <Section title={m.import_destinations()} actions={editable && needsCalibration ? <ActionBar actions={[addCalibration]} /> : undefined}>
        <Destinations op={op} editable={editable} write={write} />
      </Section>
      <Section title={m.import_review_sessions()}>
        <Sessions op={op} editable={editable} write={write} />
      </Section>
      <Section title={m.import_column_files()}>
        {op.items.some(needsCamera) ? (
          <Notice
            tone="warning"
            title={m.import_camera_needed_title()}
            actions={
              editable ? (
                <>
                  <ActionBar
                    actions={[
                      { id: "camera-recheck", label: m.apps_check_again(), run: recheck },
                      ...(!AddCamera && noCameraSaved ? [{ id: "camera-add", label: m.equipment_add_camera(), run: () => void navigate({ to: "/settings/equipment" }) }] : []),
                    ]}
                  />
                  {AddCamera && noCameraSaved ? <AddCamera onSaved={() => void recheck()} /> : null}
                </>
              ) : undefined
            }
          >
            {op.items.filter(needsCamera).map((i) => pathText(i.relativePath)).join(", ")}
          </Notice>
        ) : null}
        <Items op={op} editable={editable} write={write} locationName={locationName} />
      </Section>
      <Section title={m.import_copy_or_move()}>
        <SegmentedField
          label={m.import_copy_or_move()}
          value={mode}
          options={[
            { value: "copy", label: m.import_copy() },
            { value: "move", label: m.import_move() },
          ]}
          onChange={onMode}
          disabled={!editable}
        />
      </Section>
    </>
  )
}

type Write = <T>(call: () => Promise<ActionResult<T>>) => Promise<ActionResult<T>>

function Destinations({ op, editable, write }: { op: ImportOperation_Serialize; editable: boolean; write: Write }) {
  const m = useMessages()
  const roleName = (d: ImportDestination) => (d.role === "captures" ? m.import_captures_location() : m.import_calibration_location())
  const several = (d: ImportDestination) => op.destinations.filter((x) => x.role === d.role).length > 1
  const columns: Column<ImportDestination>[] = [
    { id: "location", header: m.import_destination(), rowHeader: true, truncate: true, sortValue: (d) => d.name, cell: (d) => d.name },
    { id: "role", header: m.project_col_kind(), sortValue: roleName, cell: roleName },
    { id: "items", header: m.import_column_files(), align: "right", sortValue: (d) => d.items, cell: (d) => (d.chosen ? `${formatCount(d.items)} · ${formatBytes(d.bytes)}` : "–") },
    { id: "free", header: m.run_check_space(), align: "right", sortValue: (d) => d.freeBytes, cell: (d) => (d.freeBytes === null ? "–" : m.import_free({ size: formatBytes(d.freeBytes) })) },
    {
      id: "writable",
      header: m.import_writable(),
      sortValue: (d) => d.writability.state,
      cell: (d) => (d.writability.state === "writable" ? m.import_writable() : d.writability.state === "not_writable" ? m.import_not_writable() : m.status_not_checked()),
    },
  ]
  return (
    <BoxTable
      label={m.import_destinations()}
      rows={op.destinations}
      columns={columns}
      getRowId={(d) => `${d.role}:${d.locationId}`}
      rowLabel={(d) => d.name}
      primaryRowAction={(d) =>
        !editable || d.chosen || !several(d) ? null : { id: "use-location", label: m.import_use_location(), run: () => write(() => library.importChooseLocation(op.id, op.revision, d.role, d.locationId)) }
      }
      empty={m.import_nothing_to_import()}
    />
  )
}

function sessionName(m: Messages, s: ImportSession_Serialize): string {
  return [s.object ?? m.session_no_object(), s.filter ?? "–", ...(s.exposureSeconds !== null ? [formatExposure(s.exposureSeconds)] : []), ...(s.night ? [formatNight(s.night)] : [])].join(" · ")
}

const kindName = (m: Messages, k: InputKind) => (k === "dark" ? m.calibration_kind_dark() : k === "flat" ? m.calibration_kind_flat() : m.calibration_kind_bias())
const noKind = (m: Messages, k: InputKind) => (k === "dark" ? m.calibration_no_darks() : k === "flat" ? m.calibration_no_flats() : m.calibration_no_bias())

/** How one kind of a new light session reads (STO-IMP-AC-11): the user's answer first, else what matching found. */
function kindStateText(m: Messages, r: ImportKindReview_Serialize): string {
  if (r.choice === "no") return m.calibration_choice_none()
  if (r.choice === "later") return m.calibration_choice_waiting()
  if (r.state.state === "declined") return m.calibration_choice_none()
  if (r.state.state === "not_found") return m.status_not_found()
  if (r.state.state === "suggested") return r.choice === "accept" ? m.calibration_choice_pinned() : m.calibration_choice_suggested()
  return m.calibration_choice_pinned_auto()
}

const calibrationText = (m: Messages, s: ImportSession_Serialize) => s.calibration.map((r) => `${kindName(m, r.kind)}: ${kindStateText(m, r)}`).join(" · ")

function Sessions({ op, editable, write }: { op: ImportOperation_Serialize; editable: boolean; write: Write }) {
  const m = useMessages()
  const navigate = useNavigate()
  const AddFilter = useAddFilter()
  const recheck = () => write(() => library.importRecheck(op.id, op.revision))
  const [selected, setSelected] = useState<string[]>([])
  const split = useSplitDraft(op)
  // A preview's sessions are not the import's: no session choice applies to them until the limits are applied.
  const previewing = split.sessions !== null
  const choosing = editable && !previewing
  const id = (s: ImportSession_Serialize) => String(s.items[0] ?? s.key)
  const targetText = (s: ImportSession_Serialize) => (s.target ? s.target.designation : m.import_type_unclassified())
  const columns: Column<ImportSession_Serialize>[] = [
    { id: "session", header: m.session_label(), rowHeader: true, truncate: true, sortValue: (s) => sessionName(m, s), cell: (s) => sessionName(m, s) },
    { id: "frames", header: m.sessions_column_frames(), align: "right", sortValue: (s) => s.items.length, cell: (s) => formatCount(s.items.length) },
    { id: "framing", header: m.project_col_framing(), sortValue: (s) => s.framing, cell: (s) => (s.merged ? m.import_framings_merged({ count: 1 }) : s.framing !== null ? m.domain_session_framing({ n: s.framing }) : m.project_framing_unknown()) },
    { id: "target", header: m.sessions_column_target(), sortValue: targetText, cell: (s) => (s.targetChosen || s.target ? targetText(s) : s.recommended ? m.import_target_recommended({ name: s.recommended.designation }) : targetText(s)) },
    { id: "calibration", header: m.import_column_calibration(), truncate: true, sortValue: (s) => calibrationText(m, s), cell: (s) => calibrationText(m, s) },
  ]
  // STO-IMP-FR-03: a FILTER no filter of the light's rig matches; the prompt holds nothing back.
  const unknown = [...new Map(op.items.flatMap((i) => (i.unknownFilter ? [[`${i.unknownFilter.equipmentId}:${i.unknownFilter.value}`, i.unknownFilter] as const] : []))).values()]
  // One answer per kind: confirm a suggestion, or No / later for a kind with nothing pinned.
  const calibrationActions = (s: ImportSession_Serialize, seq: number): MenuItem[] =>
    s.calibration.flatMap((r): MenuItem[] => {
      const choose = (choice: "accept" | "no" | "later", shown: ImportCalibrationInput_Serialize | null) => write(() => library.importChooseCalibration(op.id, op.revision, seq, r.kind, choice, shown))
      const suggested = r.state.state === "suggested" ? r.state.input : null
      if (r.state.state !== "not_found" && !suggested) return []
      return [
        ...(suggested && r.choice !== "accept" ? [{ id: `accept-${r.kind}`, label: m.import_calibration_use_suggested({ kind: kindName(m, r.kind) }), run: () => choose("accept", suggested) }] : []),
        { id: `no-${r.kind}`, label: noKind(m, r.kind), run: () => choose("no", null) },
        { id: `later-${r.kind}`, label: m.import_calibration_later({ kind: kindName(m, r.kind) }), run: () => choose("later", null) },
      ]
    })
  const rowActions = (s: ImportSession_Serialize): MenuItem[] => {
    if (!choosing) return []
    const seq = s.items[0]
    if (seq === undefined) return []
    return [
      ...(s.recommended && s.target?.id !== s.recommended.id ? [{ id: "use-recommended", label: m.import_use_named_target({ name: s.recommended.designation }), run: () => write(() => library.importChooseTarget(op.id, op.revision, seq, s.recommended!.id)) }] : []),
      ...(s.target ? [{ id: "unclassified", label: m.import_file_unclassified(), run: () => write(() => library.importChooseTarget(op.id, op.revision, seq, null)) }] : []),
      ...calibrationActions(s, seq),
      ...(s.merged ? [{ id: "resplit", label: m.import_resplit_framings(), run: () => write(() => library.importResplitSession(op.id, op.revision, seq)) }] : []),
    ]
  }
  return (
    <>
      <SplitLimitsFields op={op} editable={editable} write={write} split={split} />
      {unknown.map((u) => (
        <Notice
          key={`${u.equipmentId}:${u.value}`}
          tone="warning"
          title={m.session_unknown_filter({ value: u.value })}
          actions={AddFilter ? <AddFilter rigId={u.equipmentId} value={u.value} onSaved={() => void recheck()} /> : <ActionButton action={{ id: "add-unknown-filter", label: m.equipment_add_value_to_rig({ value: u.value, rig: u.rigName }), run: () => void navigate({ to: "/settings/equipment" }) }} />}
        />
      ))}
      <DataTable
        label={m.import_review_sessions()}
        rows={split.sessions ?? op.sessions}
        columns={columns}
        getRowId={id}
        rowLabel={(s) => sessionName(m, s)}
        rowActions={rowActions}
        scroll="none"
        selection={choosing ? { selected, onChange: setSelected, rowLabel: (s) => sessionName(m, s) } : undefined}
        batchActions={(ids) => [
          {
            id: "merge",
            label: m.import_merge_framings({ count: ids.length }),
            unavailable: ids.length < 2 ? { action: m.actions_blocked({ action: m.import_merge_framings({ count: ids.length }) }), reason: m.import_merge_two(), blockers: [] } : undefined,
            run: async () => {
              const result = await write(() => library.importMergeSessions(op.id, op.revision, ids.map(Number)))
              if (result.ok) setSelected([])
              return result
            },
          },
        ]}
        empty={m.import_no_lights()}
      />
    </>
  )
}

/** A templated destination with the tokens it left out (STO-IMP-FR-07); a
 * row held for naming no folder still names them. */
function NamedPath({ m, path, omitted }: { m: Messages; path: string | undefined; omitted: string[] | undefined }) {
  const leftOut = leftOutText(m, omitted)
  if (!path) return leftOut ?? "–"
  return leftOut ? `${path} · ${leftOut}` : path
}

function cameraText(m: Messages, i: ImportItem): string {
  const q = i.camera
  if (!q) return "–"
  if (q.choices.length === 0) return m.import_camera_none({ model: q.model })
  const chosen = q.choices.find((c) => c.cameraId === q.chosen)
  return chosen ? chosen.name : q.choices.length > 1 || q.chosen === null ? m.import_camera_needed() : q.choices[0]!.name
}

function Items({ op, editable, write, locationName }: { op: ImportOperation_Serialize; editable: boolean; write: Write; locationName: (id: string) => string }) {
  const m = useMessages()
  const [done, setDone] = useState<{ seq: number; name: string; excluded: boolean; failed?: string } | null>(null)
  const [selected, setSelected] = useState<string[]>([])
  const state = (item: ImportItem) => (item.block ? blockText(m, item.block, locationName) : item.duplicate ? duplicateText(m, item.duplicate) : phaseText(m, item.phase))
  const columns: Column<ImportItem>[] = [
    { id: "file", header: m.session_column_file(), rowHeader: true, truncate: true, sortValue: (i) => pathText(i.relativePath), cell: (i) => nameText(i.relativePath) },
    { id: "type", header: m.import_column_type(), sortValue: (i) => frameTypeText(m, itemType(i)), cell: (i) => (i.userType ? m.import_type_typed({ type: frameTypeText(m, i.userType) }) : frameTypeText(m, i.classification)) },
    { id: "into", header: m.import_column_into(), truncate: true, sortValue: (i) => (i.destinationPath ? pathText(i.destinationPath) : undefined) ?? null, cell: (i) => <NamedPath m={m} path={(i.destinationPath ? pathText(i.destinationPath) : undefined)} omitted={i.omitted} /> },
    { id: "size", header: m.import_column_size(), align: "right", sortValue: (i) => i.sizeBytes, cell: (i) => formatBytes(i.sizeBytes) },
    { id: "camera", header: m.import_column_camera(), truncate: true, sortValue: (i) => (i.camera ? cameraText(m, i) : null), cell: (i) => cameraText(m, i) },
    {
      id: "state",
      header: m.import_column_state(),
      truncate: true,
      sortValue: state,
      cell: (i) => (i.phase === "blocked" ? <StatusBadge kind="item" value="blocked" label={state(i)} /> : state(i)),
    },
  ]
  const rowActions = (item: ImportItem): MenuItem[] => {
    if (!editable) return []
    const typeItems: MenuItem[] = TYPES.filter((t) => t !== itemType(item)).map((t) => ({ id: `type-${t}`, label: frameTypeText(m, t), run: () => write(() => library.importSetType(op.id, op.revision, item.seq, t)) }))
    // Leave out and Take back in act at once and offer Undo in this dialog, where a toast would sit behind it (063 FR-029).
    const setExcluded = async (excluded: boolean) => {
      const result = await write(() => library.importSetExcluded(op.id, op.revision, item.seq, excluded))
      if (result.ok) setDone({ seq: item.seq, name: nameText(item.relativePath), excluded })
      return result
    }
    const choices = item.camera?.choices ?? []
    const cameraItems: MenuItem[] = choices.map((c) => ({ id: `camera-${c.cameraId}`, label: m.import_use_camera({ name: c.name }), run: () => write(() => library.importChooseCamera(op.id, op.revision, [item.seq], c.cameraId)) }))
    return [
      ...(choices.length > 0 ? [{ submenu: m.import_choose_camera(), items: cameraItems }] : []),
      { submenu: m.import_type_as(), items: typeItems },
      item.excluded ? { id: "include", label: m.import_take_back(), run: () => setExcluded(false) } : { id: "exclude", label: m.import_leave_out(), run: () => setExcluded(true) },
    ]
  }
  // One answer for every selected dark or bias: the cameras all of them offer.
  const cameraBatch = (ids: string[]): Action[] => {
    const picked = op.items.filter((i) => ids.includes(String(i.seq)) && i.camera && i.camera.choices.length > 0)
    const common: ImportCameraOption[] = picked.length === 0 ? [] : picked[0]!.camera!.choices.filter((c) => picked.every((i) => i.camera!.choices.some((x) => x.cameraId === c.cameraId)))
    return common.map((c) => ({
      id: `camera-${c.cameraId}`,
      label: m.import_use_camera({ name: c.name }),
      run: async () => {
        const result = await write(() => library.importChooseCamera(op.id, op.revision, picked.map((i) => i.seq), c.cameraId))
        if (result.ok) setSelected([])
        return result
      },
    }))
  }
  // One Type as for the selection: each write names the revision the last one returned, so the chain is not refused as stale.
  const typeAll = async (ids: string[], type: NamingFrameType) => {
    let revision = op.revision
    let result: Awaited<ReturnType<Write>> | undefined
    for (const id of ids) {
      result = await write(() => library.importSetType(op.id, revision, Number(id), type))
      if (!result.ok) return result
      revision = (result.data as ImportOperation_Serialize).revision
    }
    setSelected([])
    return result
  }
  const undo = () => {
    if (!done) return
    // The write names the revision the dialog holds now, which the write above refreshed.
    void write(() => library.importSetExcluded(op.id, op.revision, done.seq, !done.excluded)).then((result) => setDone(result.ok ? null : { ...done, failed: failureMessage(m, result.failure) }))
  }
  return (
    <>
      {done ? (
        <Notice
          tone="info"
          title={done.excluded ? m.import_left_out_notice({ name: done.name }) : m.import_taken_back_notice({ name: done.name })}
          actions={<ActionBar actions={[{ id: "undo", label: m.wrapup_undo(), run: undo }]} />}
        >
          {done.failed}
        </Notice>
      ) : null}
      <DataTable
        label={m.import_column_files()}
        rows={op.items}
        columns={columns}
        getRowId={(i) => String(i.seq)}
        rowLabel={(i) => nameText(i.relativePath)}
        rowActions={rowActions}
        selection={editable ? { selected, onChange: setSelected, rowLabel: (i) => nameText(i.relativePath) } : undefined}
        batchActions={(ids) => [{ submenu: m.import_type_as(), items: TYPES.map((t) => ({ id: `batch-type-${t}`, label: frameTypeText(m, t), run: () => typeAll(ids, t) })) }, ...cameraBatch(ids)]}
        scroll="frame"
        empty={m.import_nothing_to_import()}
      />
    </>
  )
}
