/**
 * First-run setup (LIB-FR-01, LIB-FR-27, LIB-FR-31, D-W172; journeys J18,
 * J19): one page at `/setup`, with no step strip. `/setup/locations` and
 * `/setup/index` redirect here (routes.tsx).
 *
 * In order, the page holds:
 * - the language select, with no machine-translation line (D-W172);
 * - the locations, one table per role. Captures is required; Calibration is
 *   optional. Folders come from the native picker
 *   (locations.tsx). On Windows, the Developer Mode row checks the
 *   processing location for symlinks (`library_check_symlinks`) and never
 *   blocks setup; macOS and Linux show no such row;
 * - the Scan section: the newest scans' counts, which name the locations
 *   they cover, the complete scope, and read provisional while a scan runs
 *   (LIB-FR-03). It shows no planning criterion (D-W175).
 *
 * The footer's Start scan stays disabled until a Captures location is
 * registered (LIB-FR-01), with only a short hover note. Nothing else gates
 * it: it scans every location not scanned yet. Once every location was
 * scanned, Open library replaces it and finishes setup.
 *
 * Setup ends only by finishing: Open library records the exit in the library
 * (`library_leave_setup("finish")`, LIB-FR-31), then hands over to Home. There
 * is no defer exit (owner ruling 2026-12-10). The first exit of a library that
 * had not started setup starts the orientation walk (walk.tsx); a later one
 * does not. The shell opens setup at launch while the library has not
 * started it (app/shell.tsx); Settings › Help also opens it.
 */
import { ProgressStatus } from "@/components/app/progress-status"
import { useQueryClient } from "@tanstack/react-query"
import { useNavigate } from "@tanstack/react-router"
import { Aperture, FolderPlus, Play } from "lucide-react"
import { type ReactNode, useState } from "react"
import { useRefreshOnEvent } from "@/api/events"
import { type ActionResult, library, type LocationRole, type SetupExit, SCAN_PROGRESS_EVENT } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { onWindows } from "@/app/shortcuts"
import { ActionBar } from "@/components/app/actions"
import { Box } from "@/components/app/box"
import type { Action, StepFlow } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { ActionError } from "@/components/app/feedback"
import { Section } from "@/components/app/page"
import { StatusBadge } from "@/components/app/status"
import { SetupFrame } from "@/components/templates/app-frame"
import { StepPage } from "@/components/templates/step-page"
import { formatCount, formatList } from "@/lib/format"
import { DeveloperModeCheck } from "./developer-mode"
import { LanguageField } from "./language-field"
import { AddLocationDialog, failureDetail, isScanning, type LocationRow, locationColumns, ROLES, roleTitle, useLocationActions, useLocationRows } from "./locations"
import { readFailureText } from "@/components/app/run-result"
import { settingsWrite } from "./queries"
import { startWalk } from "./walk"

const activeRows = (rows: LocationRow[] | null) => (rows ?? []).filter((r) => r.state.location.lifecycle === "active")
const hasCaptures = (active: LocationRow[]) => active.some((r) => r.state.location.role === "captures")
/** Every available location has a scan: one that is not available cannot be scanned, so it does not hold setup open. */
const allScanned = (active: LocationRow[]) => active.length > 0 && active.every((r) => r.scan !== null || r.state.location.availability !== "available")

/**
 * Leave setup for Home by `exit` (LIB-FR-01, LIB-FR-27): the library records
 * it first, so a refused write keeps the user in setup. The walk opens only
 * when the write reports the library's first exit.
 */
function useExitSetup(): (exit: SetupExit) => Promise<ActionResult<unknown> | undefined> {
  const navigate = useNavigate()
  const client = useQueryClient()
  return async (exit) => {
    const left = await library.libraryLeaveSetup(exit)
    if (!left.ok) return left
    // A read still on its way must not land over the committed state.
    const key = libraryKey("librarySetupState")
    await client.cancelQueries({ queryKey: key })
    client.setQueryData(key, left.data.state)
    void navigate({ to: "/" })
    if (left.data.firstExit) startWalk()
    return undefined
  }
}

function Frame({ children }: { children: ReactNode }) {
  const m = useMessages()
  return <SetupFrame brand={{ name: m.app_name(), icon: Aperture }}>{children}</SetupFrame>
}

/** The newest scans' counts, summed over the locations, and the locations they cover (LIB-FR-03). */
function scanCounts(rows: LocationRow[]) {
  const scanned = rows.filter((r) => r.scan !== null)
  const scans = scanned.flatMap((r) => (r.scan ? [r.scan] : []))
  const sum = (pick: (p: (typeof scans)[number]["progress"]) => number) => scans.reduce((total, scan) => total + pick(scan.progress), 0)
  return {
    scans: scans.length,
    discovered: sum((p) => p.discovered),
    read: sum((p) => p.metadataRead),
    unsupported: sum((p) => p.unsupported),
    unreadable: sum((p) => p.unreadable),
    // A location's scope is complete once its newest scan completed; partial, failed or running scans leave it provisional.
    complete: scanned.filter((r) => r.scan?.state === "completed").length,
    covered: scanned.map((r) => r.state.location.name),
  }
}

/** When the earliest running scan began, for the elapsed time of the setup scan's indeterminate progress. */
function runningSince(rows: LocationRow[]): string | null {
  const starts = rows.filter(isScanning).flatMap((r) => (r.scan ? [r.scan.startedAt] : []))
  return starts.sort()[0] ?? null
}

/** The first failure of `results`, else the last success; nothing when there was nothing to run. */
function firstFailure(results: ActionResult<unknown>[]): ActionResult<unknown> | undefined {
  return results.find((result) => !result.ok) ?? results.at(-1)
}

// ---------------------------------------------------------------------------
// /setup
// ---------------------------------------------------------------------------

export function SetupPage() {
  const m = useMessages()
  const client = useQueryClient()
  const exit = useExitSetup()
  const { rows, error, retry } = useLocationRows()
  const actions = useLocationActions(rows)
  const [adding, setAdding] = useState<LocationRole | null>(null)
  // A scan that starts or settles changes the rows: SetupFrame mounts no status bar, so the page listens itself.
  useRefreshOnEvent(SCAN_PROGRESS_EVENT, libraryKey("libraryListOperations"))
  useRefreshOnEvent(SCAN_PROGRESS_EVENT, libraryKey("libraryListLocations"))
  const active = activeRows(rows)
  const captures = hasCaptures(active)
  const unscanned = active.filter((r) => !r.scan && !isScanning(r) && r.state.location.availability === "available")
  const running = active.some(isScanning)
  const finished = captures && allScanned(active)

  const start: Action = {
    id: "setup-start-scan",
    label: m.setup_start_scan(),
    icon: Play,
    run: async () => {
      const scans: ActionResult<unknown>[] = []
      for (const row of unscanned) scans.push(await settingsWrite(client, () => library.libraryStartScan(row.state.location.id)))
      return firstFailure(scans)
    },
  }
  const openLibrary: Action = { id: "setup-open-library", label: m.setup_open_library(), run: () => exit("finish") }
  // No Captures location: Start scan is disabled with a short hover note, never a standing explanation (owner ruling 2026-12-10).
  const noCaptures: Action["unavailable"] = { action: m.actions_blocked({ action: start.label }), reason: m.setup_captures_needed(), blockers: [], native: true }
  const status = running ? m.setup_footer_running() : unscanned.length > 0 ? m.setup_footer_unindexed({ count: unscanned.length, n: formatCount(unscanned.length) }) : finished ? m.setup_footer_finished() : undefined
  const canOpenUnscanned = captures && !finished && !running
  // One step and no strip (D-W172): the footer carries Start scan, then Open library. Setup has no skip.
  // The step's label names its region: the page title, so no two regions share the Scan section's name.
  const flow: StepFlow = {
    steps: [{ id: "setup", label: m.setup_welcome_title(), state: "current", optional: canOpenUnscanned, summary: status }],
    current: "setup",
    ordered: false,
    proceed: finished ? openLibrary : { ...start, unavailable: captures ? undefined : noCaptures },
    // Journey J18 S3a: with a Captures location the user may open the library without scanning; Start scan stays the primary action.
    skip: canOpenUnscanned ? openLibrary : undefined,
    next: null,
  }
  const counts = scanCounts(active)
  const provisional = running || counts.complete < counts.scans
  const columns = locationColumns(m, { role: false })

  return (
    <Frame>
      <StepPage
        title={m.setup_welcome_title()}
        flow={flow}
        strip={false}
        step={
          <>
            <LanguageField />
            {error ? <ActionError message={readFailureText(m, error)} onRetry={retry} /> : null}
            {ROLES.map((role) => {
              const copy = roleTitle(m, role)
              const required = role === "captures"
              const roleRows = active.filter((r) => r.state.location.role === role)
              const add: Action = { id: `add-${role}`, label: roleRows.length === 0 ? copy.add : m.setup_add_another(), icon: FolderPlus, opensDialog: true, run: () => setAdding(role) }
              return (
                <Section key={role} id={`setup-${role}`} title={copy.title} description={required ? m.setup_required() : m.site_optional()} actions={<ActionBar actions={[add]} />}>
                  <DataTable
                    label={copy.list}
                    rows={roleRows}
                    columns={columns}
                    getRowId={(r) => r.state.location.id}
                    rowLabel={(r) => r.state.location.name}
                    rowActions={actions.rowActions}
                    expand={failureDetail}
                    loading={rows === null && !error}
                    scroll="none"
                    empty={required ? <StatusBadge kind="role" value="unset" label={m.setup_captures_needed()} /> : m.status_not_set()}
                  />
                </Section>
              )
            })}
            {onWindows() ? <DeveloperModeCheck rows={active} /> : null}
            <Section id="setup-scan" title={m.setup_scan_title()}>
              {running ? <ProgressStatus label={m.setup_footer_running()} startedAt={runningSince(active)} /> : null}
              {counts.scans > 0 ? (
                <Box id="setup-scan-counts" level={3} title={m.setup_scan()} actions={provisional ? <StatusBadge kind="scanScope" value="provisional" /> : undefined}>
                  <KeyValueList
                    columns={2}
                    items={[
                      { label: m.setup_stat_discovered(), value: formatCount(counts.discovered) },
                      { label: m.setup_stat_read(), value: formatCount(counts.read) },
                      { label: m.setup_stat_unsupported(), value: formatCount(counts.unsupported) },
                      { label: m.setup_stat_unreadable(), value: formatCount(counts.unreadable) },
                      { label: m.status_complete_scope(), value: m.setup_stat_complete_value({ done: formatCount(counts.complete), total: formatCount(active.length) }) },
                      { label: m.common_locations(), value: formatList(counts.covered) },
                    ]}
                  />
                </Box>
              ) : null}
            </Section>
            <AddLocationDialog role={adding} open={adding !== null} onOpenChange={(open) => !open && setAdding(null)} />
            {actions.dialogs}
          </>
        }
      />
    </Frame>
  )
}
