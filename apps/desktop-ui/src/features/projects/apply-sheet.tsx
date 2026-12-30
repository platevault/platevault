/**
 * The Apply sheet (066 VSEL-FR-14 to 21, 069 PREP-FR-04/08/15/18): one
 * `project_apply_preview` read, held as the reviewed basis while the sheet
 * is open. It lists, in order: what blocks Apply (each with where it is
 * resolved), the facts (input mode, Project folder, entries, footprint), the
 * pending changes it applies, the corrected values it writes to patched
 * copies, what `View (previous)/` still holds, the copies
 * a tool changed, the files PlateVault didn't place (ticked ones move into
 * the new View), and the new View as a folder tree.
 *
 * Apply sends exactly the reviewed read's revision and basis digest. When a
 * later read differs, the sheet says the Project changed and keeps the
 * reviewed basis until the user asks for the latest, so nothing is applied
 * that the user did not see; the library refuses a stale basis anyway.
 * Starting Apply closes the sheet: the View tab follows the run.
 */
import { hashKey, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query"
import { RefreshCw } from "lucide-react"
import { useEffect, useReducer, useRef, useState } from "react"
import type { ApplyPreview_Serialize, CorrectedValue_Serialize, ForeignFile_Serialize, LocationState, NativePathWire, ProjectInputs_Serialize, SymlinkCapability, ViewPlanEntry } from "@/api/ipc"
import { data, library } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useReconnect } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { labelOf, nightOf, useSessionSummaries } from "@/components/domain/session-label"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Action, Blocker, Column, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { ActionError, Notice, TableSkeleton } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { useFollowLink } from "@/components/app/links"
import { Section } from "@/components/app/page"
import { failureMessage, failureRoute, readFailureMessage } from "@/components/app/run-result"
import { type ViewFolderNode, ViewFolderTree } from "@/components/domain/view-folder-tree"
import { failureOf } from "@/api/ipc"
import type { ProjectPageProps } from "@/app/shell-contract"
import { formatBytes, formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { ProgressStatus } from "@/components/app/progress-status"
import { beginApply, useApplyRun } from "./apply-run"
import { gateReducer, type Gate, openGate } from "./apply-gate"
import { CAPABILITY, sheetBlocker, changeSession, changeSource, changesFolderLayout, changeText, fieldText, pendingGroupName, plannedFrames, sourceText, staleDiff, type StaleReason, staleSessions, staleText } from "./apply-words"
import { applyMissing, applyPreviewQuery, inputsQuery, type ProjectHeader, projectWrite } from "./queries"
import { CalibrationPlacedSection, reviewItems } from "./apply-review"
import { PreviousTable } from "./previous-panel"
import { footprintText, modeText, pathText } from "./words"
import { componentsKey, pathComponents, pathKey } from "@/lib/native-path"

/** The sheet's two reads differ in what Apply would do. */
function sameBasis(a: ApplyPreview_Serialize, b: ApplyPreview_Serialize): boolean {
  return a.basisDigest === b.basisDigest && a.desiredRevision === b.desiredRevision
}

/** Whether two reads of one basis name the same kept files as missing. */
function sameMissing(a: ApplyPreview_Serialize, b: ApplyPreview_Serialize): boolean {
  const before = (a.keptMissing ?? []).map(pathText)
  const after = (b.keptMissing ?? []).map(pathText)
  return before.length === after.length && before.every((p, i) => p === after[i])
}

/**
 * The stale reasons of one pair of reads (VSEL-FR-21), worked out in an effect after the sheet commits, never during render:
 * a newly stale sheet shows with Apply disabled before the comparison runs. The diff runs once per pair of read snapshots
 * (react-query keeps a read's identity when its data is unchanged); null until it has run for this pair.
 */
function useStaleReasons(reviewed: ApplyPreview_Serialize | null, latest: ApplyPreview_Serialize | null): StaleReason[] | null {
  const [done, setDone] = useState<{ reviewed: ApplyPreview_Serialize; latest: ApplyPreview_Serialize; reasons: StaleReason[] } | null>(null)
  // The pair last compared: the diff runs in the effect itself (a state updater could run during render) and once per pair.
  const last = useRef<typeof done>(null)
  useEffect(() => {
    if (!reviewed || !latest || (last.current?.reviewed === reviewed && last.current.latest === latest)) return
    last.current = { reviewed, latest, reasons: staleDiff(reviewed, latest) }
    setDone(last.current)
  }, [reviewed, latest])
  return done && done.reviewed === reviewed && done.latest === latest ? done.reasons : null
}

/**
 * The change list read for the reviewed plan (J21 S9, J25 S5). The list comes
 * from `project_inputs`, a separate read: it counts only once it is of the
 * revision the plan was built from, so a slow, failed or later read never
 * stands in for the changes Apply makes.
 */
type ChangeReview = { state: "loading" } | { state: "unread"; message: string } | { state: "mismatch" } | { state: "ready"; inputs: ProjectInputs_Serialize }

function changeReview(m: Messages, gate: Gate, reviewed: ApplyPreview_Serialize | null): ChangeReview {
  if (gate.phase === "failed") {
    const failure = failureOf(gate.error)
    return { state: "unread", message: failure ? readFailureMessage(m, failure) : "" }
  }
  // A cached list never stands in: the asset revision (a light marked Unusable) moves the plan without moving the Project revision.
  if (gate.phase !== "ready" || !reviewed) return { state: "loading" }
  if (gate.rows.desired.revision !== reviewed.desiredRevision) return { state: "mismatch" }
  return { state: "ready", inputs: gate.rows }
}

/**
 * The change-list gate of one open sheet (see `apply-gate`). The sheet reads
 * `project_inputs` itself, outside the shared query, so its read never joins
 * a fetch the View started before the open. A shared-query read counts only
 * when the cache saw it start after the open.
 * shortcut: a refresh that cancels and restarts an in-flight read starts no new fetch in TanStack Query, so it is not counted; the sheet's own read or Retry covers it.
 */
function useChangeGate(projectId: string) {
  const client = useQueryClient()
  const [gate, dispatch] = useReducer(gateReducer, openGate)
  const token = useRef(0)
  useEffect(() => {
    const hash = hashKey(inputsQuery(projectId).queryKey)
    return client.getQueryCache().subscribe((event) => {
      if (event.type !== "updated" || event.query.queryHash !== hash) return
      if (event.action.type === "fetch") dispatch({ type: "background-start" })
      else if (event.action.type === "success" && event.action.data) dispatch({ type: "background-success", rows: event.action.data as ProjectInputs_Serialize })
      else if (event.action.type === "success" || event.action.type === "error") dispatch({ type: "background-error" })
    })
  }, [client, projectId])
  const read = async () => {
    const current = ++token.current
    dispatch({ type: "issue", token: current })
    try {
      const rows = await data(library.projectInputs(projectId))
      // A read with no list is no list: it never enables Apply.
      dispatch(rows ? { type: "result", token: current, ok: true, rows } : { type: "result", token: current, ok: false, error: null })
    } catch (error) {
      dispatch({ type: "result", token: current, ok: false, error })
    }
  }
  useEffect(() => {
    void read()
  }, [])
  return { gate, read }
}

export function ApplySheet({ header, developerMode, onClose }: { header: ProjectHeader; onClose: () => void } & ProjectPageProps) {
  const m = useMessages()
  const client = useQueryClient()
  // A fresh read every time the sheet opens: it checks the originals and the folders now.
  const preview = useQuery({ ...applyPreviewQuery(header.id), staleTime: 0, refetchOnMount: "always" })
  const [reviewed, setReviewed] = useState<ApplyPreview_Serialize | null>(null)
  const [ticked, setTicked] = useState<string[]>([])
  const [startFailure, setStartFailure] = useState<string | null>(null)
  const keepOpen = useRef(false)
  // The start is in flight: the library checks every original before it reserves the Project.
  const starting = useApplyRun(header.id)?.phase === "starting"
  // The reviewed basis is the first read that finished after the sheet opened; a cached one never stands in for it.
  // A failed read keeps the last good data, so only a successful read counts.
  if (!reviewed && preview.status === "success" && !preview.isFetching) setReviewed(preview.data)
  // A kept file that went missing leaves the basis digest as it was: the same basis read again shows its missing paths at once (they need no second confirmation).
  if (reviewed && preview.status === "success" && !preview.isFetching && sameBasis(reviewed, preview.data) && !sameMissing(reviewed, preview.data)) setReviewed(preview.data)
  const shown = reviewed
  const stale = reviewed !== null && preview.data !== undefined && !sameBasis(reviewed, preview.data)
  // Stale is a constant-time check, so Apply is disabled on the render that sees the new read; the reasons follow once the sheet has committed.
  const reasons = useStaleReasons(stale ? reviewed : null, stale ? (preview.data ?? null) : null)
  const reasonSessions = useSessionSummaries(reasons ? staleSessions(reasons) : [])
  // Like the preview, the change list counts only when read after the sheet opened (or after Show latest).
  const { gate, read: readChanges } = useChangeGate(header.id)
  const changes = changeReview(m, gate, reviewed)
  const label = m.project_apply()
  const blockers = useBlockers(header, shown)
  // VSEL-FR-09: a held input the build can't place holds Apply until it is reconnected, located or removed.
  const unresolved = shown?.unresolved ?? []
  const blocked = (reason: string) => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  // The same check as the header action: the sheet also opens from the URL. The page already reads this; the sheet adds no read of its own.
  const sessionInputs = useQuery({ ...inputsQuery(header.id), refetchOnMount: false })
  const missing = applyMissing(m, header, sessionInputs.data?.desired.sessions.length)
  const apply: Action = {
    id: "apply",
    label,
    kind: "primary",
    unavailable: missing
      ? blocked(missing)
      : !reviewed
      ? blocked(m.view_tree_loading())
      : stale
        ? blocked(m.view_sheet_stale())
        : changes.state === "loading"
          ? blocked(m.view_changes_loading())
          : changes.state === "unread"
            ? blocked(m.view_changes_unread())
            : changes.state === "mismatch"
              ? blocked(m.view_changes_mismatch())
              : blockers.length > 0 || unresolved.length > 0
                ? { action: m.actions_blocked({ action: label }), reason: m.refusal_blockers({ count: Math.max(blockers.length, unresolved.length) }), blockers }
                : undefined,
    // A start that failed in a way a second try may fix keeps the sheet open on what was reviewed; any other outcome closes it.
    run: async () => {
      if (!reviewed) return
      setStartFailure(null)
      const chosen = reviewed.foreign.filter((f) => ticked.includes(pathKey(f.path)))
      const result = await beginApply(
        client,
        {
          projectId: reviewed.projectId,
          desiredRevision: reviewed.desiredRevision,
          basisDigest: reviewed.basisDigest,
          ticked: chosen.map((f) => f.path),
        },
        chosen,
      )
      if (!result.ok && failureRoute(result.failure) === "retry") {
        keepOpen.current = true
        setStartFailure(failureMessage(m, result.failure))
      }
    },
  }
  // A read again becomes the reviewed basis only when it succeeded: a failed refetch still
  // carries the last good data, which must not replace the reviewed plan or clear the selections.
  const adopt = (next: { status: string; data?: ApplyPreview_Serialize }) => {
    if (next.status !== "success" || !next.data) return
    setReviewed(next.data)
    setTicked([])
  }
  const refresh = async () => {
    const [next] = await Promise.all([preview.refetch(), readChanges()])
    adopt(next)
  }
  // A leftover decision moves the leftovers and the blockers but not the plan's basis: the same basis read again replaces the reviewed one, keeping the ticks; any other read waits behind Show latest changes.
  const rereadLeftovers = async () => {
    const next = await preview.refetch()
    if (next.status !== "success" || !next.data) return
    const latest = next.data
    setReviewed((current) => (current && sameBasis(current, latest) ? latest : current))
    setTicked((current) => current.filter((path) => latest.foreign.some((f) => pathKey(f.path) === path)))
  }
  // Retry takes Apply's own path: the dialog's commit settles a run and closes the sheet unless the start failed retryably again.
  const retrying = useRef(false)
  const retry = async () => {
    if (retrying.current) return
    retrying.current = true
    try {
      await apply.run()
    } finally {
      retrying.current = false
    }
    if (keepOpen.current) keepOpen.current = false
    else onClose()
  }
  const error = preview.error ? failureOf(preview.error) : null
  return (
    <FormDialog open onOpenChange={(next) => {
      if (next) return
      // The run that failed to start settles right after it set this: the dialog's own close is skipped once.
      if (keepOpen.current) keepOpen.current = false
      else onClose()
    }} title={m.common_apply_named({ name: header.name })} size="lg" confirm={apply}>
      {stale ? (
        <Notice tone="warning" title={m.view_sheet_stale()}>
          {reasons ? (
            <ul>
              {reasons.map((reason) => staleText(m, reason, (id) => labelOf(m, reasonSessions, id), (id) => nightOf(reasonSessions, id))).map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          ) : null}
          <ActionButton
            action={{
              id: "show-latest",
              label: m.view_sheet_refresh(),
              icon: RefreshCw,
              run: () => {
                void readChanges()
                setReviewed(preview.data ?? null)
                setTicked([])
              },
            }}
          />
        </Notice>
      ) : null}
      {starting ? <ProgressStatus label={m.view_apply_starting()} /> : null}
      {missing ? <Notice tone="warning" title={m.actions_blocked({ action: label })}>{missing}</Notice> : null}
      {startFailure ? <ActionError message={m.view_apply_not_started_reason({ reason: startFailure })} onRetry={() => void retry()} /> : null}
      {error ? <ActionError message={readFailureMessage(m, error)} onRetry={() => void preview.refetch()} /> : null}
      {shown?.blockers.some((b) => b.blocker === "symlinks_unavailable") ? (
        <DeveloperModeNotice
          check={developerMode}
          projectId={header.id}
          onChecked={async () => {
            // The next finished read becomes the reviewed basis: the check asked the platform now.
            // The reviewed read stays shown until then, so the check row (and its result) stays mounted.
            adopt(await preview.refetch())
          }}
        />
      ) : null}
      {shown?.mode === "symlinks" && shown.blockers.some(copiesAnswers) ? <CopiesInstead projectId={header.id} footprint={shown.otherModeFootprint} /> : null}
      {!shown && !error ? <TableSkeleton rows={4} columns={2} label={m.view_tree_loading()} /> : null}
      {shown ? <SheetBody header={header} preview={shown} blockers={blockers} ticked={ticked} onTick={setTicked} changes={changes} onRefresh={refresh} onReviewed={rereadLeftovers} /> : null}
    </FormDialog>
  )
}

/**
 * Symlinks need Windows Developer Mode (PREP-FR-15, J24 S1a): Open Windows
 * settings starts the OS settings page; the check is Settings' own
 * Developer Mode row (`DeveloperModeCheck`), run on the Project's chosen
 * processing location and only on a click, its result kept for that folder
 * alone. Each finished check, and each Check again of the setting, reads the
 * preview again, so the Apply basis follows the preview and never the registry
 * bit alone. The row is the one owner of Open Windows settings; the notice
 * offers it only when no row is mounted. Use copies for this Project switches the Project's input mode,
 * a pending change for the next Apply, and never the Settings default. A
 * Siril Project gets no Use copies: its `Processing/Siril/` sets are
 * symlinks in either mode (PREP-FR-17).
 */
function DeveloperModeNotice({ projectId, check: Check, onChecked }: { projectId: string; check: ProjectPageProps["developerMode"]; onChecked: () => Promise<unknown> }) {
  const m = useMessages()
  const { useCopies, parent } = useCopiesChoice(projectId)
  const checks = useProbes(parent)
  const last = checks.at(-1)
  const checkedAt = last?.submittedAt
  const [readFor, setReadFor] = useState<number | undefined>(undefined)
  // Only a newly finished check reads the preview again.
  useEffect(() => {
    if (checkedAt === undefined || checkedAt === readFor) return
    setReadFor(checkedAt)
    void onChecked()
  }, [checkedAt, readFor, onChecked])
  // Open Windows settings has one owner: the check row when it is mounted, else the notice.
  const openSettings: Action | null = Check ? null : { id: "open-windows-settings", label: m.settings_open_windows_settings(), run: () => library.libraryOpenDeveloperSettings() }
  const rows = parent === null ? [] : [{ state: { location: { role: "captures", path: parent, name: pathText(parent) } } as LocationState }]
  return (
    <Notice
      tone="warning"
      title={m.apply_refused_developer_mode_notice()}
      actions={
        <>
          {openSettings ? <ActionButton action={openSettings} /> : null}
          {useCopies ? <ActionButton action={useCopies} /> : null}
        </>
      }
    >
      {m.view_developer_mode_off()}
      {Check ? <Check rows={rows} refusal={{ recheck: onChecked }} /> : null}
    </Notice>
  )
}

/**
 * Use copies for this Project (PREP-FR-15): switches this Project's input mode,
 * a pending change for the next Apply, never the Settings default. Until the
 * application is known it is not offered: a Siril Project must never see it.
 */
function useCopiesChoice(projectId: string): { useCopies: Action | null; siril: boolean; parent: NativePathWire | null } {
  const m = useMessages()
  const client = useQueryClient()
  const inputs = useQuery(inputsQuery(projectId))
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const desired = inputs.data?.desired
  const profileId = desired?.settings.profileId ?? null
  const kind = profileId === null ? "none" : profiles.data?.find((p) => p.id === profileId)?.kind
  const useCopies: Action | null =
    desired && kind !== undefined && kind !== "siril"
      ? { id: "use-copies", label: m.project_use_copies(), run: () => projectWrite(client, () => library.projectSetViewSettings(projectId, desired.revision, { ...desired.settings, mode: "copies" })) }
      : null
  return { useCopies, siril: kind === "siril", parent: desired?.settings.parent ?? null }
}

/**
 * The refusals a Symlinks View can answer with Copies (PREP-AC-08): the
 * processing location holds no links, or the application may write through
 * them. Copies is offered with its footprint and changes nothing until
 * chosen; a Siril Project is asked for another processing location instead.
 */
function CopiesInstead({ projectId, footprint }: { projectId: string; footprint: ApplyPreview_Serialize["otherModeFootprint"] }) {
  const m = useMessages()
  const { useCopies, siril } = useCopiesChoice(projectId)
  return (
    <Notice tone="warning" title={m.apply_refusal_copies_title()} actions={useCopies ? <ActionButton action={useCopies} /> : null}>
      {siril ? m.apply_refusal_other_location() : m.apply_refusal_copies_body({ footprint: footprintText(m, footprint) })}
    </Notice>
  )
}

/** The blockers a Symlinks View answers with Copies. */
const copiesAnswers = (b: ApplyPreview_Serialize["blockers"][number]) => b.blocker === "links_unsupported" || (b.blocker === "unsupported_capability" && b.capability === "input")

/** The symlink checks of `folder` (the Developer Mode row's mutation) that finished since the notice opened, oldest first; none for another folder. */
function useProbes(folder: NativePathWire | null): { submittedAt: number; data: SymlinkCapability | undefined }[] {
  const [since] = useState(() => Date.now())
  return useMutationState({
    filters: { status: "success", predicate: (mutation) => folder !== null && mutation.state.variables === folder && mutation.state.submittedAt >= since },
    select: (mutation) => ({ submittedAt: mutation.state.submittedAt, data: mutation.state.data as SymlinkCapability | undefined }),
  })
}

/** A sheet blocker; `chooseFolder` rows carry a direct Choose folder button in their Where cell. */
type SheetBlocker = Blocker & { chooseFolder?: true }

/**
 * Choose folder… from the blocker row: the chooser, then the Project's View settings saved with that
 * folder and its own mode and application. Null until the settings are read. A cancelled chooser changes nothing.
 */
function useChooseResultsFolder(projectId: string, needed: boolean): Action | null {
  const m = useMessages()
  const client = useQueryClient()
  // Read only while a blocker row offers the button, so the sheet's own reads are unchanged otherwise.
  const desired = useQuery({ ...inputsQuery(projectId), enabled: needed }).data?.desired
  if (!desired) return null
  return {
    id: "apply-choose-results-folder",
    label: m.import_choose_folder_title(),
    opensDialog: true,
    run: async () => {
      const picked = await library.libraryPickFolder()
      if (!picked.ok || !picked.data) return picked
      return projectWrite(client, () => library.projectSetViewSettings(projectId, desired.revision, { ...desired.settings, parent: picked.data }))
    },
  }
}

function useBlockers(header: ProjectHeader, preview: ApplyPreview_Serialize | null): SheetBlocker[] {
  const m = useMessages()
  const sessionIds = (preview?.blockers ?? []).flatMap((b) => ("sessionId" in b && typeof b.sessionId === "string" ? [b.sessionId] : []))
  const sessions = useSessionSummaries(sessionIds)
  const viewLink = { to: "/projects/$projectId", params: { projectId: header.id }, search: { stage: "view" } }
  return (preview?.blockers ?? []).map((b) => {
    const row = sheetBlocker(m, b, (id) => labelOf(m, sessions, id), viewLink)
    return b.blocker === "no_processing_location" ? { ...row, chooseFolder: true as const } : row
  })
}

const hasFootprint = (f: ApplyPreview_Serialize["footprint"]) => f.frames > 0 || f.bytes > 0 || f.linked > 0

function SheetBody({
  header,
  preview,
  blockers,
  ticked,
  onTick,
  changes,
  onRefresh,
  onReviewed,
}: {
  header: ProjectHeader
  preview: ApplyPreview_Serialize
  blockers: SheetBlocker[]
  ticked: string[]
  onTick: (ids: string[]) => void
  changes: ChangeReview
  onRefresh: () => Promise<void>
  onReviewed: () => Promise<void>
}) {
  const m = useMessages()
  const follow = useFollowLink()
  const first = preview.appliedGeneration === null
  const changeCount = first ? m.project_apply_first() : changes.state === "ready" ? formatCount(changes.inputs.pending.length) : "–"
  const chooseFolder = useChooseResultsFolder(header.id, blockers.some((b) => b.chooseFolder))
  const blockerColumns: Column<SheetBlocker & { id: string }>[] = [
    { id: "blocker", header: m.apply_sheet_blocker(), cell: (b) => b.label, sortValue: (b) => b.label, rowHeader: true, truncate: true },
    { id: "where", header: m.apply_sheet_where(), cell: (b) => (b.chooseFolder && chooseFolder ? <ActionButton action={chooseFolder} /> : (b.where ?? "–")), sortValue: (b) => b.where ?? "" },
  ]
  const foreignColumns: Column<ForeignFile_Serialize>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (f) => pathText(f.path), sortValue: (f) => pathText(f.path), rowHeader: true, truncate: true },
  ]
  const footprint = preview.footprint
  // Files already reviewed are not asked about again (STO-FR-10): only the pending ones are listed.
  const unreviewed = preview.leftovers.filter((l) => l.review === "pending")
  const keptMissing = preview.keptMissing ?? []
  return (
    <>
      {unreviewed.length > 0 ? (
        <Section title={m.project_previous_title()}>
          <PreviousTable projectId={header.id} items={unreviewed} after={onReviewed} />
        </Section>
      ) : null}
      {blockers.length > 0 ? (
        <Section title={m.apply_sheet_blockers({ count: blockers.length })}>
          <BoxTable
            label={m.apply_sheet_blockers({ count: blockers.length })}
            rows={blockers.map((b, i) => ({ ...b, id: String(i) }))}
            columns={blockerColumns}
            getRowId={(b) => b.id}
            rowLabel={(b) => b.label}
            onRowClick={(b) => (b.link ? follow(b.link) : undefined)}
            rowActions={(b) => (b.link ? [{ id: "resolve", label: m.verb_fix(), run: () => follow(b.link!) }] : [])}
          />
        </Section>
      ) : null}
      <UnresolvedSection header={header} preview={preview} />
      <KeyValueList
        items={[
          { label: m.project_view_mode(), value: modeText(m, preview.mode) },
          ...((preview.corrected ?? []).length > 0 ? [{ label: m.apply_sheet_delivery(), value: m.apply_sheet_delivery_patched() }] : []),
          { label: m.view_project_folder(), value: preview.projectFolder ? pathText(preview.projectFolder) : m.apply_blocker_no_view_folder(), mono: preview.projectFolder !== null },
          { label: m.dialog_changes(), value: changeCount },
          { label: m.view_entries(), value: formatCount(preview.entries.length) },
          { label: m.apply_sheet_mode_details(), value: preview.mode === "symlinks" ? m.apply_mode_details_symlinks() : m.apply_mode_details_copies() },
          // Nothing to place: both footprints would read 0 B, so neither row is shown.
          ...(hasFootprint(footprint) || hasFootprint(preview.otherModeFootprint)
            ? [
                { label: m.view_footprint(), value: footprintText(m, footprint) },
                { label: m.apply_sheet_other_mode({ mode: modeText(m, preview.mode === "symlinks" ? "copies" : "symlinks") }), value: footprintText(m, preview.otherModeFootprint) },
              ]
            : []),
          ...spaceItems(m, preview),
          ...reviewItems(m, preview),
          ...(unreviewed.length > 0 ? [{ label: m.project_previous_title(), value: m.apply_refused_previous({ count: unreviewed.length }) }] : []),
        ]}
      />
      {(preview.modeIncompatible ?? []).length > 0 ? (
        <Section title={m.apply_sheet_unlinkable({ n: formatCount((preview.modeIncompatible ?? []).length) })}>
          <BoxTable
            label={m.apply_sheet_unlinkable({ n: formatCount((preview.modeIncompatible ?? []).length) })}
            rows={[...(preview.modeIncompatible ?? [])]}
            columns={[
              { id: "file", header: m.dialog_col_file(), cell: (e) => pathText(e.path), sortValue: (e) => pathText(e.path), rowHeader: true, truncate: true },
              { id: "size", header: m.view_footprint(), cell: (e) => formatBytes(e.sizeBytes), sortValue: (e) => e.sizeBytes },
            ]}
            getRowId={(e) => pathKey(e.path)}
          />
        </Section>
      ) : null}
      {(preview.unsupported ?? []).length > 0 ? (
        <Notice tone="warning" title={m.apply_sheet_unsupported()}>
          {(preview.unsupported ?? []).map((c) => CAPABILITY[c](m)).join(" · ")}
        </Notice>
      ) : null}
      <ChangesSection review={changes} first={first} plan={preview} onRefresh={onRefresh} />
      <CalibrationPlacedSection placed={preview.calibration ?? []} />
      {keptMissing.length > 0 ? (
        <Section title={m.apply_sheet_kept_missing()}>
          <BoxTable label={m.apply_sheet_kept_missing()} rows={keptMissing} columns={[{ id: "file", header: m.dialog_col_file(), cell: pathText, sortValue: pathText, rowHeader: true, truncate: true }]} getRowId={pathText} />
        </Section>
      ) : null}
      <CorrectedSection values={preview.corrected ?? []} />
      {preview.changedCopies.length > 0 ? (
        <Section title={m.view_changed_copies()}>
          <BoxTable label={m.view_changed_copies()} rows={[...preview.changedCopies]} columns={[{ id: "file", header: m.dialog_col_file(), cell: pathText, sortValue: pathText, rowHeader: true, truncate: true }]} getRowId={pathText} />
        </Section>
      ) : null}
      {preview.foreign.length > 0 ? (
        <Section title={m.project_apply_unplaced()}>
          <BoxTable
            label={m.project_apply_unplaced()}
            rows={preview.foreign}
            columns={foreignColumns}
            getRowId={(f) => pathKey(f.path)}
            selection={{ selected: ticked, onChange: onTick, rowLabel: (f) => pathText(f.path) }}
          />
        </Section>
      ) : null}
      <Section title={m.view_new_view()}>
        <ViewFolderTree tree={folderTree(preview.entries)} mode={preview.mode === "symlinks" ? "symlink" : "copy"} label={m.view_tree_of({ name: header.name })} />
      </Section>
    </>
  )
}

const UNRESOLVED_REASON = {
  offline: (m: Messages) => m.status_offline(),
  missing: (m: Messages) => m.status_missing(),
  unreadable: (m: Messages) => m.status_unreadable(),
  retired: (m: Messages) => m.status_retired(),
  trashed: (m: Messages) => m.status_trashed(),
} as const

/**
 * The held inputs the build can't place (VSEL-FR-09, VSEL-AC-09): each offers
 * Reconnect (not when every copy is retired), Locate a copy, and Remove
 * session from Project, which writes at the reviewed revision. Apply cannot
 * omit one silently.
 */
function UnresolvedSection({ header, preview }: { header: ProjectHeader; preview: ApplyPreview_Serialize }) {
  const m = useMessages()
  const client = useQueryClient()
  const follow = useFollowLink()
  const rows = (preview.unresolved ?? []).map((u, i) => ({ ...u, id: String(i) }))
  const sessions = useSessionSummaries(rows.map((r) => r.sessionId))
  const Reconnect = useReconnect()
  const [reconnecting, setReconnecting] = useState<{ locationId: string; n: number } | null>(null)
  // shortcut: a session on several locations reconnects its first; the row names the file, not the location. Upgrade when the preview carries the location id.
  const reconnect = (sessionId: string) => {
    const locationId = sessions.get(sessionId)?.locationIds[0]
    if (Reconnect && locationId) setReconnecting((c) => ({ locationId, n: (c?.n ?? 0) + 1 }))
    else follow({ to: "/settings/locations", search: locationId ? { locationId } : {} })
  }
  if (rows.length === 0) return null
  const actions = (r: (typeof rows)[number]): MenuItem[] => [
    ...(r.reason === "retired" ? [] : [{ id: "reconnect", label: m.project_add_reconnect(), run: () => reconnect(r.sessionId) }]),
    { id: "locate", label: m.project_add_locate(), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: r.sessionId } }) },
    { id: "remove", label: m.project_remove(), run: () => projectWrite(client, () => library.projectRemoveSessions(header.id, preview.desiredRevision, [r.sessionId])) },
  ]
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "session", header: m.review_col_session(), cell: (r) => labelOf(m, sessions, r.sessionId), sortValue: (r) => labelOf(m, sessions, r.sessionId), rowHeader: true, truncate: true },
    { id: "reason", header: m.import_column_reason(), cell: (r) => UNRESOLVED_REASON[r.reason](m), sortValue: (r) => r.reason },
    { id: "file", header: m.dialog_col_file(), cell: (r) => pathText(r.path), sortValue: (r) => pathText(r.path), truncate: true },
  ]
  return (
    <Section title={m.project_add_unresolved()}>
      <BoxTable label={m.project_add_unresolved()} rows={rows} columns={columns} getRowId={(r) => r.id} rowLabel={(r) => labelOf(m, sessions, r.sessionId)} rowActions={actions} />
      {Reconnect && reconnecting ? <Reconnect key={reconnecting.n} locationId={reconnecting.locationId} /> : null}
    </Section>
  )
}

/**
 * The changes this Apply makes, each with its source (J21 S9, J25 S5); the
 * View tab offers their Discard. Before the first Apply nothing is pending
 * against an installed View, so the list is the reviewed selection: each
 * session with the lights it includes. Until the list is of the reviewed
 * plan's revision it says it is loading, unread or of another revision,
 * never that nothing changes.
 */
function ChangesSection({ review, first, plan, onRefresh }: { review: ChangeReview; first: boolean; plan: ApplyPreview_Serialize; onRefresh: () => Promise<void> }) {
  const m = useMessages()
  const ready = review.state === "ready" ? review.inputs : null
  const frames = ready ? plannedFrames(ready.desired.captures, plan.entries) : undefined
  const rows = ready ? (first ? selectionRows(m, ready, plan) : ready.pending.map((change) => ({ text: (n: Words, g: Words) => changeText(m, change, n, g, frames), session: changeSession(change), source: sourceText(m, changeSource(change)) }))) : []
  const sessions = useSessionSummaries(rows.flatMap((r) => r.session ?? []))
  if (review.state === "loading") return <TableSkeleton rows={2} columns={2} label={m.view_changes_loading()} />
  if (review.state === "unread")
    return (
      <Notice tone="warning" title={m.view_changes_unread()}>
        <ActionError message={review.message} onRetry={() => void onRefresh()} />
      </Notice>
    )
  if (review.state === "mismatch")
    return (
      <Notice tone="warning" title={m.view_changes_mismatch()}>
        <ActionButton action={{ id: "show-latest-changes", label: m.view_sheet_refresh(), icon: RefreshCw, run: onRefresh }} />
      </Notice>
    )
  if (!ready || rows.length === 0) return null
  const name = (id: string) => labelOf(m, sessions, id)
  const groupName = pendingGroupName(m, ready.desired.groups, ready.pending)
  const shown = rows.map((r, i) => ({ id: String(i), change: r.text(name, groupName), source: r.source }))
  const columns: Column<(typeof shown)[number]>[] = [
    { id: "change", header: m.dialog_changes(), cell: (r) => r.change, sortValue: (r) => r.change, rowHeader: true, truncate: true },
    { id: "source", header: m.project_change_source(), cell: (r) => r.source, sortValue: (r) => r.source },
  ]
  const relayout = !first && changesFolderLayout(ready.desired.groups, ready.pending)
  return (
    <Section title={m.dialog_changes()}>
      {relayout ? <Notice tone="warning" title={m.project_apply_readd_view()} /> : null}
      <BoxTable label={m.dialog_changes()} rows={shown} columns={columns} getRowId={(r) => r.id} rowLabel={(r) => r.change} />
    </Section>
  )
}

/**
 * The corrected values this Apply writes (J23 S10, PREP-FR-03): each held
 * session's corrected field, with the value its header holds and the
 * corrected value. The library works the list out the way Apply's report
 * does, so the two agree. The sheet offers no per-value choice: Apply only
 * delivers corrections already recorded.
 */
function CorrectedSection({ values }: { values: readonly CorrectedValue_Serialize[] }) {
  const m = useMessages()
  const sessions = useSessionSummaries(values.flatMap((v) => v.sessionId ?? []))
  const title = m.apply_sheet_corrected({ count: values.length, n: formatCount(values.length) })
  const session = (v: CorrectedValue_Serialize) => {
    if (v.sessionId && sessions.has(v.sessionId)) return labelOf(m, sessions, v.sessionId)
    return v.night ? formatNight(v.night) : "–"
  }
  const rows = values.map((v, i) => ({ id: String(i), session: session(v), field: fieldText(m, v.field), header: v.header ?? "–", corrected: v.corrected ?? "–" }))
  const columns: Column<(typeof rows)[number]>[] = [
    { id: "session", header: m.review_col_session(), cell: (r) => r.session, sortValue: (r) => r.session, truncate: true },
    { id: "field", header: m.view_col_field(), cell: (r) => r.field, sortValue: (r) => r.field, rowHeader: true },
    { id: "header", header: m.view_col_recorded(), cell: (r) => r.header, sortValue: (r) => r.header, truncate: true },
    { id: "corrected", header: m.view_col_corrected(), cell: (r) => r.corrected, sortValue: (r) => r.corrected, truncate: true },
  ]
  return (
    <Section id="apply-corrected" title={title}>
      <BoxTable label={title} rows={rows} columns={columns} getRowId={(r) => r.id} rowLabel={(r) => `${r.session} · ${r.field}`} empty={m.apply_sheet_corrected_none()} />
    </Section>
  )
}

/** Words an id: a session's or a group's name. */
type Words = (id: string) => string

/**
 * The first Apply's list: each session of the reviewed selection with the lights the reviewed plan places, in its group.
 * The plan's light entries count, not the stored inclusion flags: a light marked Unusable after it was added keeps its flag but is not in the plan.
 */
function selectionRows(m: Messages, inputs: ProjectInputs_Serialize, plan: ApplyPreview_Serialize): { text: (sessionName: Words, groupName: Words) => string; session: string; source: string }[] {
  const sessionOf = new Map(inputs.desired.captures.map((c) => [c.captureKey, c.sessionId]))
  return inputs.desired.sessions.map((s) => {
    const lights = plan.entries.filter((e) => e.source.source === "light" && sessionOf.get(e.source.captureKey) === s.sessionId).length
    return {
      text: (sessionName, groupName) => m.project_apply_first_session({ session: sessionName(s.sessionId), frames: m.project_frames_count({ count: lights, n: lights }), group: groupName(s.groupId) }),
      session: s.sessionId,
      source: sourceText(m, "project"),
    }
  })
}

/**
 * J25 S5: in Copies mode the installed View stays until the swap, so the
 * peak holds both Views; the volume already holds the installed one, so
 * the new View's bytes must fit in the free space.
 * shortcut: clones count at full size, so an all-clone View can overstate
 * the peak and flag a shortfall; upgrade when the footprint carries clone bytes.
 */
function spaceItems(m: Messages, preview: ApplyPreview_Serialize) {
  const peak = preview.installedFootprint.bytes + preview.footprint.bytes
  const free = preview.freeBytes
  const short = free !== null && free < preview.footprint.bytes
  // An unreadable volume leaves the shortfall unknown, never passing.
  const freeText = preview.freeUnreadable ? m.status_unreadable() : free === null ? "–" : short ? `${formatBytes(free)} · ${m.apply_refused_space()}` : formatBytes(free)
  // The volume's free space reads in both modes; only Copies holds two Views at the peak.
  return [...(preview.mode === "copies" ? [{ label: m.apply_sheet_peak_space(), value: formatBytes(peak) }] : []), { label: m.run_check_space(), value: freeText }]
}

/** The new View as folders, each counting the entries directly inside and their bytes (links count 0 B). A folder's `path` is its components' lossless key. Each entry's path is already relative to `View/` (`ViewPlanEntry`), so every component is a real folder or file name. */
export function folderTree(entries: readonly ViewPlanEntry[]): ViewFolderNode {
  const root: ViewFolderNode = { name: "View", path: "", entries: 0, bytes: 0, children: [] }
  for (const entry of entries) {
    const parts = pathComponents(entry.path)
    let node = root
    for (const part of parts.slice(0, -1)) {
      const key = componentsKey(part)
      const path = node.path === "" ? key : `${node.path}/${key}`
      let child = node.children.find((c) => c.path === path)
      if (!child) {
        child = { name: pathText(part), path, entries: 0, bytes: 0, children: [] }
        node.children.push(child)
      }
      node = child
    }
    node.entries += 1
    node.bytes += entry.placement.kind === "symlink" ? 0 : entry.sizeBytes
  }
  return root
}
