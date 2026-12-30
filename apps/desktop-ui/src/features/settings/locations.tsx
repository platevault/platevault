/**
 * Registered locations as Settings › Locations and setup's Locations and
 * Index steps show them (LIB-FR-01, LIB-FR-21): the rows, their columns,
 * the row actions and the dialogs behind them. Every row is the library's
 * read (`library_list_locations`) beside the location's newest scan
 * (`library_list_operations`); every write goes through `settingsWrite`, so
 * a refusal keeps the dialog and its draft, and a stale revision reads the
 * location again.
 *
 * - Add location…: the role, a folder from the native picker
 *   (`library_pick_folder`: Cancel answers `null` and changes nothing) and
 *   a display name. Registering records access only; it indexes nothing.
 * - Rename…, Rescan (Scan now before the first scan; Retry for a location
 *   that is not available, whose recorded access failure the row unfolds),
 *   Choose folder again… for a location that is offline or missing, Grant
 *   access… (the same re-pick) for one that is unreadable, and Retire
 *   location… after the library's review, which a pinned calibration file
 *   blocks. A dialog keeps only the location's id and reads the row from the
 *   current read on every render, so a Save after `conflict` names the
 *   revision read again and the user's edits stay.
 * - Remap… (LIB-FR-07, D11): a folder from the native picker (Cancel sends
 *   nothing), the library's durable review of moving the location there
 *   (`library_review_remap`: the frames whose bytes match, and what blocks
 *   the move), then Remap at that review's revision (`library_apply_remap`).
 *   No file changes; a refusal of either shows and the row keeps its path.
 *   A location whose folder is not the registered one, or can't be
 *   verified, offers it as Re-point… and not Choose folder again…, which
 *   the library refuses for a folder that doesn't match.
 *
 * Each location's volume used and free space and Low space badge come from
 * the same read (`library_list_locations`), under the share the Locations
 * page's Low space section saves. Its frame count and footprint (LIB-FR-21)
 * come from `library_location_footprints`, one read for every row.
 *
 * A running scan is read (`library_scan_status`) until it settles: the row's
 * detail shows its progress, the result is announced, and the reads are
 * read again (J19 S7). A folder no scan has read since it failed is listed in
 * the row's detail and scanned again on its own (`library_retry_scope`, J19
 * S12-S13), until a scan reads it or a whole-location scan replaces the list;
 * the root is never listed, as Rescan scans it.
 */
import { ProgressStatus } from "@/components/app/progress-status"
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { FolderSearch, Play, RotateCw, ShieldCheck } from "lucide-react"
import { type ReactNode, useEffect, useRef, useState, useSyncExternalStore } from "react"
import { type ActionResult, type Availability, library, type LocationFootprint, type LocationRole, type LocationState, type NativePathWire, type RemapBlockReason, type RemapReview_Serialize, type RetireBlock, type RetirePinProject, type ScanOperation, type VolumeKind } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { useRowIssues } from "@/app/row-issues"
import { withIssueItems } from "@/components/app/issue-actions"
import { ActionButton } from "@/components/app/actions"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import type { DataTableExpand } from "@/components/app/data-table"
import { DateText, KeyValueList, PathText } from "@/components/app/data"
import { ActionError, announce, Notice, UnknownValue } from "@/components/app/feedback"
import { SelectField, TextField } from "@/components/app/fields"
import { fieldBlockers, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { StatusBadge } from "@/components/app/status"
import { labelOf, useSessionSummaries } from "@/components/domain/session-label"
import { LocationFreeSpace } from "@/components/domain/location-space"
import { formatBytes, formatCount, formatList } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { useMakeDefault } from "./archive-default"
import { isConflict, readFailureText } from "@/components/app/run-result"
import { footprintsQuery, invalidateSettingsReads, locationsQuery, type ScanHistory, scanHistoryQuery, scopeKey, settingsWrite } from "./queries"
import { nameText, pathText } from "@/lib/path-text"
import { pathKey } from "@/lib/native-path"

export const ROLES: readonly LocationRole[] = ["captures", "calibration"]

/** One registered location and its newest scan, if it was ever scanned. */
export interface LocationRow {
  state: LocationState
  scan: ScanOperation | null
  /** The location's newest scan and unread folders (`scanHistoryQuery`); without it only `scan` is read. */
  history?: ScanHistory
  /** The location's catalogued frames and their bytes (`library_location_footprints`); `undefined` before that read answers. */
  footprint?: LocationFootprint | null
  /** That read was refused: Frames and Footprint say Not read, which is not the volume's unknown space. */
  footprintFailed?: boolean
}

export function isScanning(row: LocationRow): boolean {
  return row.scan?.state === "running"
}

/** How often the location list is read again (as Activity's running-jobs read does), since no library event reports a registration. */
const LOCATIONS_REFRESH_MS = 3000

/** The registered locations with their newest scans; `null` until every read answered. */
export function useLocationRows(): { rows: LocationRow[] | null; error: unknown; retry: () => void; footprintError: unknown; retryFootprints: () => void } {
  // A location can be registered or re-selected outside this page, and the library emits no event for it: read the list again on a short interval.
  const locations = useQuery({ ...locationsQuery(), refetchInterval: LOCATIONS_REFRESH_MS })
  const footprints = useQuery(footprintsQuery())
  const states = locations.data ?? []
  const scans = useQueries({ queries: states.map((state) => scanHistoryQuery(state.location.id)) })
  const retry = () => {
    void locations.refetch()
    void footprints.refetch()
    for (const scan of scans) void scan.refetch()
  }
  const retryFootprints = () => void footprints.refetch()
  const footprintError = footprints.isError ? footprints.error : null
  const failed = locations.error ?? scans.find((scan) => scan.isError)?.error ?? null
  if (!locations.data || scans.some((scan) => scan.data === undefined)) return { rows: null, error: failed, retry, footprintError, retryFootprints }
  // A footprint read that has not answered or failed leaves its cells unknown; the rows still list.
  const footprint = (id: string) => (footprints.data ? (footprints.data.find((f) => f.locationId === id) ?? null) : undefined)
  return { rows: states.map((state, index) => ({ state, scan: scans[index]?.data?.latest ?? null, history: scans[index]?.data, footprint: footprint(state.location.id), footprintFailed: footprintError !== null })), error: null, retry, footprintError, retryFootprints }
}

/** A location that needs attention: its access failed, or it is not available (the status bar's `?issues=with-issues`). */
export function hasIssue(row: LocationRow): boolean {
  return row.state.location.lifecycle === "active" && (row.state.failure !== null || row.state.location.availability !== "available")
}

/**
 * The folders no finished scan has read since they failed, the root left out: each is scanned again on its own
 * (LIB-FR-06). A finished scan clears what it read (its complete scopes) and adds what it could not, so a retry of one
 * folder leaves the other unread folders as they were; a failed or cancelled scan clears nothing. A folder stays
 * listed until a finished scan reads it or a folder above it, or a finished whole-location scan replaces the list.
 * Read from the library (`library_unread_scopes`), so it holds after reopening.
 */
function unreadScopes(row: LocationRow): NativePathWire[] {
  if (!row.scan || isScanning(row)) return []
  return row.history?.unread ?? []
}

/** How often a running scan's status is read. */
const SCAN_POLL_MS = 1000

const scanStatusQuery = (operationId: string) => ({ ...libraryQuery("libraryScanStatus", operationId), retry: false })

/** A scan as one line: its progress while it runs, else how it settled. */
function scanStatusText(m: Messages, name: string, scan: ScanOperation): string {
  switch (scan.state) {
    case "running": {
      const found = formatCount(scan.progress.discovered)
      const read = formatCount(scan.progress.metadataRead)
      // Hashing is the slow part of a verification: its own count, beside the reads of the walk.
      const total = scan.progress.rehashTotal ?? 0
      if (total > 0) return m.location_scan_status_hashing({ name, found, read, hashed: formatCount(scan.progress.rehashed ?? 0), total: formatCount(total) })
      return m.location_scan_status_running({ name, found, read })
    }
    case "completed":
      return m.location_scan_status_completed({ name })
    case "partial": {
      const count = scan.incompleteScopes.length
      return m.location_scan_status_partial({ name, count, n: formatCount(count) })
    }
    case "failed":
      return m.location_scan_status_failed({ name })
    case "canceled":
      return m.location_scan_status_canceled({ name })
  }
}

/**
 * The scans a Retry or Rescan started, by operation id, until their watch has
 * announced how they settled. A scan can finish before the first list read
 * shows it running, so the id the write returned is the one the watch follows.
 */
let startedScans: readonly { operationId: string; locationId: string }[] = []
const startedListeners = new Set<() => void>()
function setStarted(next: typeof startedScans) {
  startedScans = next
  for (const listener of startedListeners) listener()
}
function watchStarted(result: ActionResult<ScanOperation>) {
  if (result.ok && !startedScans.some((s) => s.operationId === result.data.id)) setStarted([...startedScans, { operationId: result.data.id, locationId: result.data.locationId }])
}
function useStartedScans() {
  return useSyncExternalStore(
    (listener) => {
      startedListeners.add(listener)
      return () => void startedListeners.delete(listener)
    },
    () => startedScans,
  )
}

/**
 * Reads a scan's status until it settles, announcing it once when it
 * is first read and once when it settles, then reads the library again so the
 * row shows the settled scan. A read that fails stops the polling and says so
 * with Retry.
 */
function ScanWatch({ operationId, name }: { operationId: string; name: string }) {
  const m = useMessages()
  const client = useQueryClient()
  const status = useQuery({ ...scanStatusQuery(operationId), refetchInterval: (query) => (query.state.status === "error" || (query.state.data && query.state.data.state !== "running") ? false : SCAN_POLL_MS) })
  const said = useRef<string | null>(null)
  const settledState = status.data && status.data.state !== "running" ? status.data.state : null
  const phase = status.isError ? "error" : !status.data ? null : settledState ?? "running"
  useEffect(() => {
    if (phase === null || said.current === phase) return
    said.current = phase
    announce(phase === "error" ? m.location_scan_status_unread({ name }) : scanStatusText(m, name, status.data!))
    if (settledState) {
      void invalidateSettingsReads(client)
      setStarted(startedScans.filter((s) => s.operationId !== operationId))
    }
  }, [phase, settledState, status.data, m, name, client, operationId])
  if (!status.isError) return null
  return (
    <Notice tone="warning" title={m.location_scan_status_unread({ name })} actions={<ActionButton action={{ id: `scan-status-retry-${operationId}`, label: m.verb_retry(), icon: RotateCw, run: async () => void (await status.refetch()) }} />} />
  )
}

/** A row unfolds its recorded access failure, a running scan's progress, and the folders its last scan could not read. */
export const failureDetail: DataTableExpand<LocationRow> = {
  isExpandable: (row) => row.state.failure !== null || isScanning(row) || unreadScopes(row).length > 0,
  render: (row) => <FailureDetail row={row} />,
}

function FailureDetail({ row }: { row: LocationRow }) {
  const m = useMessages()
  const client = useQueryClient()
  // Keeps focus when a folder's button gives way to the scan it started.
  const detail = useRef<HTMLDivElement>(null)
  const failure = row.state.failure
  const { location } = row.state
  const scopes = unreadScopes(row)
  return (
    <div ref={detail} tabIndex={-1} data-location-detail="">
      {failure ? (
        <KeyValueList
          items={[
            { label: m.location_access(), value: failure.reason, mono: true },
            { label: m.location_availability(), value: <AvailabilityBadge availability={failure.availability} /> },
            { label: m.activity_recorded(), value: <DateText at={failure.recordedAt} /> },
          ]}
        />
      ) : null}
      {row.scan && isScanning(row) ? <ScanProgress name={location.name} scan={row.scan} /> : null}
      {scopes.length > 0 ? (
        <KeyValueList
          items={[
            {
              label: m.location_unread_folders_since(),
              value: (
                <>
                  <ul>
                    {scopes.map((scope, index) => (
                      <li key={scopeKey(scope)}>
                        <PathText path={pathText(scope)} truncate />
                        <ActionButton
                          action={{
                            id: `retry-scope-${index}`,
                            label: m.location_scope_retry({ path: pathText(scope) }),
                            icon: RotateCw,
                            run: async () => {
                              const started = await settingsWrite(client, () => library.libraryRetryScope(location.id, scope))
                              watchStarted(started)
                              if (started.ok) detail.current?.focus()
                              return started
                            },
                          }}
                        />
                      </li>
                    ))}
                  </ul>
                </>
              ),
            },
          ]}
        />
      ) : null}
    </div>
  )
}

/** A running scan's progress, from the status read `ScanWatch` polls, else from the row. */
function ScanProgress({ name, scan }: { name: string; scan: ScanOperation }) {
  const m = useMessages()
  const status = useQuery({ ...scanStatusQuery(scan.id), refetchInterval: LOCATIONS_REFRESH_MS })
  const shown = status.data ?? scan
  return (
    <>
      <p>
        <StatusBadge kind="operation" value="running" label={m.location_indexing()} />
        <span>{scanStatusText(m, name, shown)}</span>
      </p>
      {/* The walk has no total: indeterminate with elapsed time; the hashing pass counts toward its own total. */}
      <ProgressStatus label={m.location_indexing()} done={shown.progress.rehashed ?? 0} total={shown.progress.rehashTotal ?? undefined} unit={m.op_unit_files()} startedAt={shown.startedAt} />
    </>
  )
}

export function roleTitle(m: Messages, role: LocationRole): { title: string; add: string; list: string } {
  switch (role) {
    case "captures":
      return { title: m.status_role_captures(), add: m.location_role_captures_add(), list: m.location_role_captures_list() }
    case "calibration":
      return { title: m.status_role_calibration(), add: m.location_role_calibration_add(), list: m.location_role_calibration_list() }
  }
}

function volumeText(m: Messages, kind: VolumeKind): string {
  const words: Record<VolumeKind, string> = { local: m.settings_volume_local(), removable: m.settings_volume_removable(), network: m.settings_volume_network() }
  return words[kind]
}

function AvailabilityBadge({ availability }: { availability: Availability }) {
  const value =
    availability === "available"
      ? "online"
      : availability === "missing"
        ? "absent"
        : availability === "offline"
          ? "offline"
          : availability === "retired"
            ? "retired"
            : availability === "identity_conflict"
              ? "unverified"
              : "unreadable"
  return <StatusBadge kind="availability" value={value} />
}

function IndexedCell({ row }: { row: LocationRow }) {
  const m = useMessages()
  if (isScanning(row)) return <StatusBadge kind="operation" value="running" label={m.location_indexing()} />
  if (row.scan?.finishedAt) return <DateText at={row.scan.finishedAt} />
  return <>{m.location_not_indexed_yet()}</>
}

/** Less cell padding than the table default, with the 17rem Settings list (layout.tsx), so the columns and Actions fit the 712 px frame of a 1280 px window without Actions covering a value (e2e/locations-min-width.spec.ts). Frames and Footprint truncate with the full text on hover. */
const TIGHT = "px-0.5"
/** Free and Indexed may wrap onto a second line ("Ainda não indexado", the Low space badge), so the table's narrowest width leaves slack before the pinned Actions column. */
const WRAP = "px-0.5 whitespace-normal"

/** Name, Role (with `role`), Path, Volume (without `space`), State, Frames and Footprint (with `frames`: the frames PlateVault catalogues there and their bytes), Used and Free (with `space`: the volume's used space, and its free space with the Low space badge) and Indexed. */
export function locationColumns(m: Messages, { role, space = false, frames = false }: { role: boolean; space?: boolean; frames?: boolean }): Column<LocationRow>[] {
  return [
    { id: "name", className: TIGHT, header: m.location_col_name(), rowHeader: true, truncate: true, sortValue: (r) => r.state.location.name, cell: (r) => r.state.location.name },
    ...(role ? [{ id: "role", className: TIGHT, header: m.location_role(), sortValue: (r: LocationRow) => ROLES.indexOf(r.state.location.role), cell: (r: LocationRow) => <StatusBadge kind="role" value={r.state.location.role} /> }] : []),
    { id: "path", className: TIGHT, header: m.location_path(), truncate: true, sortValue: (r) => pathText(r.state.location.path), cell: (r) => <PathText path={pathText(r.state.location.path)} truncate /> },
    // With `space` the page carries Frames, Footprint and Free as well, and Volume would push the table past the 712 px frame of a 1280 px window.
    ...(space ? [] : [{ id: "volume", className: WRAP, header: m.location_volume(), sortValue: (r: LocationRow) => r.state.location.volumeKind, cell: (r: LocationRow) => volumeText(m, r.state.location.volumeKind) }]),
    { id: "state", className: TIGHT, header: m.location_col_state(), sortValue: (r) => r.state.location.availability, cell: (r) => <AvailabilityBadge availability={r.state.location.lifecycle === "retired" ? "retired" : r.state.location.availability} /> },
    ...(frames
      ? [
          // Unknown until the footprint read answers, never zero.
          { id: "frames", className: TIGHT, truncate: true, header: m.location_col_frames(), align: "right" as const, sortValue: (r: LocationRow) => r.footprint?.frameCount ?? null, cell: (r: LocationRow) => (r.footprintFailed ? <UnknownValue label={m.location_footprint_not_read()} /> : r.footprint ? formatCount(r.footprint.frameCount) : <UnknownValue />) },
          { id: "footprint", className: TIGHT, truncate: true, header: m.location_col_footprint(), align: "right" as const, sortValue: (r: LocationRow) => r.footprint?.footprintBytes ?? null, cell: (r: LocationRow) => (r.footprintFailed ? <UnknownValue label={m.location_footprint_not_read()} /> : r.footprint ? formatBytes(r.footprint.footprintBytes) : <UnknownValue />) },
        ]
      : []),
    ...(space
      ? [
          // Unknown while offline or unprobeable, never zero; the State column says why.
          { id: "used", className: TIGHT, header: m.location_col_used(), align: "right" as const, sortValue: (r: LocationRow) => r.state.location.usedBytes, cell: (r: LocationRow) => (r.state.location.usedBytes === null ? <UnknownValue /> : formatBytes(r.state.location.usedBytes)) },
          { id: "free", className: WRAP, header: m.location_col_free(), align: "right" as const, sortValue: (r: LocationRow) => r.state.location.freeBytes, cell: (r: LocationRow) => <LocationFreeSpace location={r.state.location} /> },
        ]
      : []),
    { id: "indexed", className: WRAP, header: m.location_col_indexed(), truncateMin: "date", sortValue: (r) => r.scan?.finishedAt ?? null, cell: (r) => <IndexedCell row={r} /> },
  ]
}

/** The last segment of a picked folder, split on the native payload: the display name it suggests. */
const folderName = nameText

/** Run the native folder picker; Cancel resolves `null` and nothing else happens. */
async function pickFolder(onPicked: (path: NativePathWire) => void) {
  const picked = await library.libraryPickFolder()
  if (picked.ok && picked.data) onPicked(picked.data)
  return picked
}

type Dialog = { kind: "rename" | "retire"; locationId: string } | { kind: "remap"; locationId: string; review: RemapReview_Serialize } | null

/** The row actions of `rows` and the dialogs they open; `rowActions` is empty for a retired location. */
export function useLocationActions(rows: LocationRow[] | null): { rowActions: (row: LocationRow) => MenuItem[]; dialogs: ReactNode } {
  const m = useMessages()
  const client = useQueryClient()
  const [dialog, setDialog] = useState<Dialog>(null)
  const makeDefault = useMakeDefault()
  const issues = useRowIssues()
  const rowActions = (row: LocationRow): MenuItem[] => {
    const { location } = row.state
    if (location.lifecycle === "retired") return []
    // A location that is not available is retried by a rescan: only a scan observes its access again (LIB-FR-07).
    const scanLabel = location.availability !== "available" ? m.verb_retry() : row.scan ? m.location_rescan() : m.location_index_now()
    const scanBlocked = isScanning(row) ? m.location_indexing() : null
    const start = (begin: (id: string) => ReturnType<typeof library.libraryStartScan>) => async () => {
      const started = await settingsWrite(client, () => begin(location.id))
      watchStarted(started)
      return started
    }
    const items: MenuItem[] = [
      {
        id: "rescan",
        label: scanLabel,
        icon: row.scan ? RotateCw : Play,
        unavailable: scanBlocked ? { action: scanLabel, reason: scanBlocked, blockers: [] } : undefined,
        run: start(library.libraryStartScan),
      },
    ]
    // Reads every frame holding a bound digest in full, so only a location that can be read offers it.
    if (location.availability === "available") {
      const label = m.location_verify_content()
      items.push({
        id: "verify-content",
        label,
        icon: ShieldCheck,
        unavailable: scanBlocked ? { action: label, reason: scanBlocked, blockers: [] } : undefined,
        run: start(library.libraryStartContentVerifyScan),
      })
    }
    items.push({ id: "rename", label: m.equipment_rename(), opensDialog: true, run: () => setDialog({ kind: "rename", locationId: location.id }) })
    if (location.availability !== "available" && location.availability !== "identity_conflict") {
      // Unreadable: Grant access re-picks the folder, so the OS grants access to it again; the library restores it only when its volume and folder still match.
      const label = location.availability === "unreadable" ? m.verb_grant_access() : m.location_choose_folder_again()
      items.push({
        id: "choose-again",
        label,
        icon: FolderSearch,
        opensDialog: true,
        run: async () => {
          const picked = await library.libraryPickFolder()
          if (!picked.ok) return picked
          if (!picked.data) return
          const path = picked.data
          return settingsWrite(client, () => library.libraryReselectLocation(location.id, path, location.decisionRevision))
        },
      })
    }
    // Another folder, or one whose identity can't be verified, is at the path: only a reviewed remap moves the location (LIB-FR-07), so Re-point is that remap.
    items.push({
      id: "remap",
      label: location.availability === "identity_conflict" ? m.verb_repoint() : m.location_remap(),
      opensDialog: true,
      run: async () => {
        const picked = await library.libraryPickFolder()
        if (!picked.ok) return picked
        if (!picked.data) return
        const review = await library.libraryReviewRemap(location.id, picked.data)
        if (!review.ok) return review
        setDialog({ kind: "remap", locationId: location.id, review: review.data })
      },
    })
    const asDefault = makeDefault(location.id)
    if (asDefault) items.push(asDefault)
    items.push({ separator: true }, { id: "retire", label: m.location_retire(), kind: "destructive", opensDialog: true, run: () => setDialog({ kind: "retire", locationId: location.id }) })
    // Dismiss for the location's own issue (offline, unreadable) and Restore for a dismissed one, as Sessions and Projects rows offer (J38 S5b).
    return withIssueItems(m, items, issues.of({ kind: "location", id: location.id }), issues.callbacks)
  }
  const close = (open: boolean) => !open && setDialog(null)
  // The row as the library reads it now, so a Save after `conflict` sends the revision read again.
  const live = dialog ? rows?.find((row) => row.state.location.id === dialog.locationId) : undefined
  const running = (rows ?? []).filter((row): row is LocationRow & { scan: ScanOperation } => row.scan !== null && isScanning(row))
  const startedWatches = useStartedScans()
  const watching = new Map<string, string>()
  for (const row of running) watching.set(row.scan.id, row.state.location.name)
  for (const s of startedWatches) if (!watching.has(s.operationId)) watching.set(s.operationId, (rows ?? []).find((r) => r.state.location.id === s.locationId)?.state.location.name ?? "")
  const dialogs = (
    <>
      {[...watching].map(([operationId, name]) => (
        <ScanWatch key={operationId} operationId={operationId} name={name} />
      ))}
      {live && dialog?.kind === "rename" ? <RenameLocationDialog row={live} open onOpenChange={close} /> : null}
      {live && dialog?.kind === "retire" ? <RetireLocationDialog row={live} open onOpenChange={close} /> : null}
      {live && dialog?.kind === "remap" ? <RemapLocationDialog row={live} review={dialog.review} onReviewed={(review) => setDialog({ kind: "remap", locationId: live.state.location.id, review })} open onOpenChange={close} /> : null}
    </>
  )
  return { rowActions, dialogs }
}

interface AddDraft {
  role: LocationRole
  path: NativePathWire | null
  name: string
}

/** Add location…: the role (fixed when `role` is given), a folder from the native picker and its display name. */
export function AddLocationDialog({ role, open, onOpenChange, onSaved }: { role: LocationRole | null; open: boolean; onOpenChange: (open: boolean) => void; onSaved?: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown } = useDialogForm<AddDraft>(open, () => ({ role: role ?? "captures", path: null, name: "" }))
  const label = m.storage_add_location()
  const errors = { path: values.path ? undefined : m.import_choose_a_folder(), name: values.name.trim() ? undefined : m.location_error_name_empty() }
  const choose: Action = {
    id: "choose-folder",
    label: values.path ? m.location_choose_again() : m.import_choose_a_folder(),
    icon: FolderSearch,
    run: () => pickFolder((path) => set({ path, ...(values.name.trim() ? {} : { name: folderName(path) }) })),
  }
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={role ? roleTitle(m, role).add : label}
      confirm={{
        id: "register-location",
        label,
        kind: "primary",
        run: () => {
          const path = values.path
          if (!path) return
          return settingsWrite(client, () => library.libraryRegisterLocation(path, values.name.trim(), values.role)).then((r) => (r.ok && onSaved?.(), r))
        },
      }}
    >
      {role ? null : <SelectField<LocationRole> label={m.location_role()} value={values.role} options={ROLES.map((value) => ({ value, label: roleTitle(m, value).title }))} onChange={(next) => set({ role: next })} />}
      <TextField label={m.location_folder()} value={values.path ? pathText(values.path) : ""} onChange={() => {}} placeholder={m.status_not_set()} readOnly mono field="path" error={errors.path} action={<ActionButton action={choose} />} />
      <TextField label={m.location_display_name()} value={values.name} onChange={(name) => set({ name })} field="name" error={shown(errors, "name")} />
    </FormDialog>
  )
}

function RenameLocationDialog({ row, open, onOpenChange }: { row: LocationRow; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { location } = row.state
  const { values, set, shown } = useDialogForm(open, () => ({ name: location.name }))
  const label = m.settings_save()
  const errors = { name: values.name.trim() ? undefined : m.location_error_name_empty() }
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={m.settings_edit_title({ name: location.name })}
      confirm={{
        id: "rename-location",
        label,
        kind: "primary",
        run: () => settingsWrite(client, () => library.libraryUpdateLocation(location.id, values.name.trim(), location.decisionRevision)),
      }}
    >
      <TextField label={m.location_display_name()} value={values.name} onChange={(name) => set({ name })} field="name" error={shown(errors, "name")} autoFocus />
    </FormDialog>
  )
}

/** A Project with its lifecycle, as the review names it: "NGC 7000 HOO (Archived)". */
function projectText(m: Messages, project: RetirePinProject): string {
  const states: Record<RetirePinProject["lifecycle"], string> = { open: m.status_open(), closing: m.status_closing(), closed: m.status_closed(), archived: m.status_archived() }
  return m.location_retire_project_state({ name: project.name, state: states[project.lifecycle] })
}

/**
 * Retire location… (LIB-FR-15, LIB-AC-16, J28 S11-S14): the library's durable
 * review of what references the location (sessions, each copy's path and the
 * Projects that reference it, the View entries placing its copies, and a
 * pinned calibration file's block), then
 * Retire at that review's id and revision. No file changes. A review is read
 * fresh on every open, and Retire is offered only while the review on screen
 * is one just read: a review refused as `conflict` stays ineligible until a
 * new one is read, even when that read fails. When the row and the review
 * disagree on availability, the row and the review are read again once per
 * disagreement, so a row that stays stale sends no further reads.
 */
function RetireLocationDialog({ row, open, onOpenChange }: { row: LocationRow; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { location } = row.state
  // Never reuse a review read earlier: each open asks the library for a new one.
  const review = useQuery({ ...libraryQuery("libraryReviewRetireLocation", location.id), enabled: open, staleTime: 0, gcTime: 0, refetchOnMount: "always", refetchOnWindowFocus: false })
  const label = m.location_retire()
  // A failed read leaves no review on screen: the one cached from before is no longer current, so it is neither shown nor sent.
  const reviewed = review.isError ? undefined : review.data
  // The review the library refused as stale: never sent again.
  const [refusedId, setRefusedId] = useState<string | null>(null)
  const fresh = reviewed !== undefined && reviewed.id !== refusedId
  const summaries = useSessionSummaries(reviewed?.sessions.map((s) => s.sessionId) ?? [])
  const changed = reviewed !== undefined && reviewed.availability !== location.availability
  // The row and the review disagree: read both again, once per disagreement, not once per review (each read makes a new one).
  const mismatch = reviewed && changed ? `${location.availability}|${reviewed.availability}` : null
  const readAgain = useRef<string | null>(null)
  useEffect(() => {
    // The row and the review agree again: the next disagreement, even the same one, is a new availability change.
    if (reviewed && !changed) readAgain.current = null
    if (mismatch && readAgain.current !== mismatch) {
      readAgain.current = mismatch
      void client.invalidateQueries({ queryKey: locationsQuery().queryKey })
      void review.refetch()
    }
  }, [mismatch, reviewed, changed, client, review])
  const blocked = reviewed?.blocked ?? []
  const pinning = (b: RetireBlock) => m.location_retire_pinned_by({ session: labelOf(m, summaries, b.sessionId), projects: b.projects.length > 0 ? formatList(b.projects.map((p) => projectText(m, p))) : m.location_retire_pin_no_project() })
  // Each copy with the Projects whose records name it.
  const projectRefs = reviewed?.references.filter((r) => r.kind === "project") ?? []
  const copyText = (assetId: string, path: string) => {
    const names = projectRefs.filter((r) => r.assetIds.includes(assetId)).map((r) => {
      const project = reviewed?.projects.find((p) => p.projectId === r.id)
      return project ? projectText(m, project) : r.name
    })
    return m.location_retire_copy({ path, projects: names.length > 0 ? formatList(names) : m.location_retire_pin_no_project() })
  }
  // Each View entry placing a copy here, by the entry's own path in the View and the Project whose View it is.
  const viewEntries = (reviewed?.references.filter((r) => r.kind === "view") ?? []).flatMap((r) =>
    (r.entries ?? []).map((e) => ({ key: `${r.id}:${pathKey(e.path)}`, path: pathText(e.path), project: r.name })),
  )
  const viewEntriesValue = !reviewed ? (
    review.isError ? m.home_read_failed() : "–"
  ) : !reviewed.consulted.includes("view") ? (
    // A review read without Views says so rather than implying none are affected.
    m.status_not_checked()
  ) : viewEntries.length === 0 ? (
    m.location_retire_view_entries_none()
  ) : (
    <ul>
      {viewEntries.map((e) => (
        <li key={e.key}>{m.location_retire_view_entry({ path: e.path, project: e.project })}</li>
      ))}
    </ul>
  )
  const blockedAction = { action: m.actions_blocked({ action: label }), blockers: [] }
  const unavailable: Action["unavailable"] = !fresh || review.isFetching
    ? { ...blockedAction, reason: review.isFetching ? m.common_loading() : review.isError ? m.home_read_failed() : reviewed ? m.location_retire_stale({ name: location.name }) : m.common_loading() }
    : changed
      ? { ...blockedAction, reason: m.location_retire_stale({ name: location.name }) }
      : blocked.length > 0
        ? { ...blockedAction, reason: m.location_retire_pinned({ count: blocked.length, n: formatCount(blocked.length) }) }
        : undefined
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.location_retire_title({ name: location.name })}
      confirm={{
        id: "retire-location",
        label,
        kind: "destructive",
        unavailable,
        run: async () => {
          // Only the review on screen, just read: never one a failed or running read has replaced.
          if (!reviewed || review.isError || review.isFetching) return
          const result = await settingsWrite(client, () => library.libraryRetireLocation(reviewed.id, location.id, reviewed.expectedRevision))
          // A conflict is a stale review: it stays named until the dialog closes, and `settingsWrite` reads a new review.
          if (isConflict(result)) setRefusedId(reviewed.id)
          return result
        },
      }}
    >
      {refusedId !== null || changed ? <Notice tone="warning" title={m.location_retire_stale({ name: location.name })} /> : null}
      {review.isError && !review.isFetching ? <ActionError message={readFailureText(m, review.error)} onRetry={() => void review.refetch()} /> : null}
      <KeyValueList
        items={[
          { label: m.location_path(), value: <PathText path={pathText(reviewed?.root ?? location.path)} /> },
          { label: m.location_availability(), value: <AvailabilityBadge availability={reviewed?.availability ?? location.availability} /> },
          {
            label: m.nav_sessions(),
            value: reviewed ? (
              <>
                {m.location_sessions_count({ count: reviewed.sessions.length, n: formatCount(reviewed.sessions.length) })}
                <ul>
                  {reviewed.sessions.map((s) => (
                    <li key={s.sessionId}>{labelOf(m, summaries, s.sessionId)}</li>
                  ))}
                </ul>
              </>
            ) : (
              "–"
            ),
          },
          {
            label: m.session_column_copies(),
            value: reviewed ? (
              <>
                {m.location_copies_count({ count: reviewed.assets.length, n: formatCount(reviewed.assets.length) })}
                <ul>
                  {reviewed.assets.map((a) => (
                    <li key={a.assetId}>{copyText(a.assetId, pathText(a.relativePath))}</li>
                  ))}
                </ul>
              </>
            ) : (
              "–"
            ),
          },
          {
            label: m.nav_projects(),
            value: reviewed ? (
              reviewed.projects.length > 0 ? (
                <>
                  {m.location_retire_projects_count({ count: reviewed.projects.length, n: formatCount(reviewed.projects.length) })}
                  <ul>
                    {reviewed.projects.map((p) => (
                      <li key={p.projectId}>{projectText(m, p)}</li>
                    ))}
                  </ul>
                </>
              ) : (
                m.location_retire_pin_no_project()
              )
            ) : (
              "–"
            ),
          },
          { label: m.location_retire_view_entries(), value: viewEntriesValue },
          { label: m.settings_retire_files(), value: m.location_no_file_changes() },
        ]}
      />
      {blocked.length > 0 ? (
        <Notice tone="warning" title={m.location_retire_pinned({ count: blocked.length, n: formatCount(blocked.length) })}>
          <ul>
            {blocked.map((b) => (
              <li key={b.sessionId}>{pinning(b)}</li>
            ))}
          </ul>
        </Notice>
      ) : null}
    </FormDialog>
  )
}

/** A block on the picked folder itself (no asset): it overlaps another registered location, or its volume can't be verified. */
function rootBlockText(m: Messages, reason: RemapBlockReason, path: string): string {
  return reason === "collision" ? m.location_remap_root_overlaps({ path }) : m.location_remap_root_unverified({ path })
}

/** Frames held back for one reason, counted. */
function framesBlockText(m: Messages, reason: RemapBlockReason, count: number, path: string): string {
  const frames = formatCount(count)
  switch (reason) {
    case "no_byte_proof":
      return m.location_remap_no_proof({ count, frames })
    case "identity_conflict":
      return m.location_remap_identity_mismatch({ count, frames })
    case "mismatch":
      return m.location_remap_differ({ count, frames })
    case "drift":
      return m.location_remap_drift({ count, frames })
    case "collision":
      // The library raises a collision only on the root; read one on a frame the same way.
      return m.location_remap_root_overlaps({ path })
  }
}

/** What blocks a remap: each root block, then one line per reason with the frames it holds back. */
function blockLines(m: Messages, review: RemapReview_Serialize): string[] {
  const path = pathText(review.proposedRoot)
  const lines: string[] = []
  const frames = new Map<RemapBlockReason, number>()
  for (const block of review.blocked) {
    if (block.assetId === null) lines.push(rootBlockText(m, block.reason, path))
    else frames.set(block.reason, (frames.get(block.reason) ?? 0) + 1)
  }
  for (const [reason, count] of frames) lines.push(framesBlockText(m, reason, count, path))
  return [...new Set(lines)]
}

/**
 * Remap… (LIB-FR-07): the review of the picked folder, then Remap at the
 * review's revision. No file changes. A review is pinned to the location's
 * revision and assets when it was made, so after `conflict` the folder is
 * reviewed again and `onReviewed` swaps that review in: the conflict shows
 * above it and Retry applies the fresh one.
 */
function RemapLocationDialog({
  row,
  review,
  onReviewed,
  open,
  onOpenChange,
}: {
  row: LocationRow
  review: RemapReview_Serialize
  onReviewed: (review: RemapReview_Serialize) => void
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const m = useMessages()
  const client = useQueryClient()
  const { location } = row.state
  const matched = review.items.length
  const label = m.location_remap_confirm({ count: matched, frames: formatCount(matched) })
  const blocked = blockLines(m, review)
  const unavailable: Action["unavailable"] = blocked.length > 0 ? { action: m.actions_blocked({ action: label }), reason: m.location_remap_refused(), blockers: blocked.map((line) => ({ label: line })) } : undefined
  const apply = async () => {
    const applied = await settingsWrite(client, () => library.libraryApplyRemap(review.id, review.expectedRevision))
    if (!isConflict(applied)) return applied
    const fresh = await library.libraryReviewRemap(location.id, review.proposedRoot)
    if (!fresh.ok) return fresh
    onReviewed(fresh.data)
    return applied
  }
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.location_remap_title({ name: location.name, path: pathText(review.proposedRoot) })}
      confirm={{ id: "remap-location", label, kind: "primary", unavailable, run: apply }}
    >
      <KeyValueList
        items={[
          { label: m.location_from(), value: <PathText path={pathText(location.path)} /> },
          { label: m.location_to(), value: <PathText path={pathText(review.proposedRoot)} /> },
          { label: m.location_col_frames(), value: m.location_remap_same_bytes({ count: matched, frames: formatCount(matched) }) },
          ...(blocked.length > 0
            ? [
                {
                  label: m.location_remap_refused(),
                  value: (
                    <ul>
                      {blocked.map((line) => (
                        <li key={line}>{line}</li>
                      ))}
                    </ul>
                  ),
                },
              ]
            : []),
          { label: m.settings_retire_files(), value: m.location_no_file_changes() },
        ]}
      />
    </FormDialog>
  )
}
