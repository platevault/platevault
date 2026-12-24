/**
 * Calibration (068 CAL-FR-03; J11 S6): the adopted masters in one list, the
 * open master's detail docked beside it. The detail names the master, the
 * sessions that use it, and lists the light sessions with the master each
 * carries for its kind, so a mis-assigned master is replaced from the right
 * master's page: Assign writes `calibration_reassign` at the session's
 * calibration generation, and the replaced pin leaves that session. A hard
 * mismatch is refused by the library with its reason. A master offered with
 * cautions is reviewed first, as on the session page, and written with the
 * cautions the review showed; cautions that changed since are shown again.
 *
 * Remove clears a pin outright (`calibration_unassign`): the kind returns to
 * no input assigned. The Current column names a pin only; a suggestion, a
 * No, a wait and a failed read each read as themselves.
 *
 * Hide (CAL-FR-16) acts on the open master with all its versions after a
 * confirmation that names the sessions pinned on any version, as the
 * library reports them (`calibration_master_use`); Hide stays off until that
 * read succeeds. A Project that uses the master refuses it, and the refusal
 * names those Projects. After every Hide or Restore, refused or not, the
 * lists are read again. The Hidden view lists hidden masters, each with Restore.
 *
 * `?master=` opens one master. Masters and sessions are read page by page
 * until a short page, so a library past one page is listed whole. shortcut:
 * the assignment list reads each session's admission (one read per
 * session), since the library has no "used by" read; move it behind one
 * when it does.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useNavigate, useSearch } from "@tanstack/react-router"
import { useRef, useState } from "react"
import { EyeOff, SlidersHorizontal } from "lucide-react"
import { type ActionResult, type CalibrationInputSummary_Serialize, type ErrorResponse, failureOf, type InputKind, type InputRef, library, type MatchOffer_Serialize, type SessionAdmission_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, Column, FileRow, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { BoxTable } from "@/components/app/box"
import { EmptyState, type PageNotice } from "@/components/app/feedback"
import { Section } from "@/components/app/page"
import { StatusBadge } from "@/components/app/status"
import { TipText } from "@/components/app/tips"
import { type CalibrationChoiceRow, type Reviewing, ReviewPick } from "@/components/domain/calibration-choices"
import { MasterAgeBadge } from "@/components/domain/master-age-badge"
import { cautionKey } from "@/components/domain/calibration-from-library"
import { keyParts, sessionLabel } from "@/components/domain/session-label"
import { ListPage } from "@/components/templates/list-page"
import { formatCount } from "@/lib/format"
import { nameText, pathText } from "@/lib/path-text"
import { type Messages, msg, verbatim } from "@/lib/i18n"
import { ActionButton } from "@/components/app/actions"
import { ImportMastersDialog, type VersionTarget } from "./calibration-import-masters"
import { RawSetsPage } from "./calibration-raw-sets"
import { MasterVersions } from "./master-versions"
import { CandidatesPage } from "./calibration-adopt"
import { readError } from "./parts"
import { admissionQuery, allHiddenMastersQuery, allMastersQuery, allSessionsQuery, homeWrite, invalidateLibraryReads } from "./queries"
import { goneOffer, inputKey, offerChoices } from "./session-calibration"

type Master = CalibrationInputSummary_Serialize

/** What the Hide dialog's fresh read found that it had not shown: reviewed in the dialog, then confirmed again. */
const CHANGED_ELSEWHERE: ErrorResponse = { code: "conflict", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }

/** The sessions pinned on, and the Projects using, a master across its versions, by key for comparison and by name for the dialog. */
function holdersOf(use: { sessions: string[]; projects: { projectId: string; name: string }[] }, labels: Map<string, string>): Map<string, string> {
  return new Map([...use.sessions.map((id) => [`session:${id}`, labels.get(id) ?? id] as const), ...use.projects.map((p) => [`project:${p.projectId}`, p.name] as const)])
}

/** The terse reason a Hide or Restore was refused by the library, or null when it was not refused. */
function refusalNotice(m: Messages, result: ActionResult<unknown>): string | null {
  if (result.ok || result.failure.source !== "library") return null
  return masterRefusalText(m, result.failure.error.masterRefusal)
}

function masterRefusalText(m: Messages, refusal: ErrorResponse["masterRefusal"]): string | null {
  if (!refusal) return null
  const projects = refusal.projects.join(", ")
  if (refusal.reason === "project_closed") return m.calibration_project_locked({ project: projects, state: m.status_closed() })
  if (refusal.reason === "project_archived") return m.calibration_project_locked({ project: projects, state: m.status_archived() })
  if (refusal.reason === "no_camera_conflict") return m.calibration_no_camera_conflict()
  if (refusal.reason === "camera_outside_conflict") return m.calibration_camera_outside_conflict()
  return m.calibration_hide_refused({ projects })
}

/** The master's file name; the id stands in while the library records no origin. */
function masterName(master: Master): string {
  const origin = master.provenance?.origin.relativePath
  const name = origin ? nameText(origin) : undefined
  return name || (master.input.form === "master" ? master.input.masterId : "")
}

const masterId = (master: Master) => (master.input.form === "master" ? master.input.masterId : "")

/** The camera column: the cameras a conflict names, else the header's camera. */
function cameraText(master: Master): string {
  return master.cameraConflict.length ? master.cameraConflict.map((choice) => choice.name).join(" / ") : (master.group.camera ?? "")
}

function kindLabel(m: Messages, kind: InputKind): string {
  return kind === "dark" ? m.calibration_kind_dark() : kind === "flat" ? m.calibration_kind_flat() : m.calibration_kind_bias()
}

function availabilityValue(a: Master["state"]["availability"]) {
  return a === "available" ? "online" : a === "retired" ? "retired" : a === "missing" ? "absent" : a === "offline" ? "offline" : "unreadable"
}

export function CalibrationPage() {
  const m = useMessages()
  const navigate = useNavigate()
  const search = useSearch({ strict: false }) as { master?: string; view?: "raws"; filter?: "to-stack" }
  const client = useQueryClient()
  const masters = useQuery(allMastersQuery(client))
  const hiddenMasters = useQuery(allHiddenMastersQuery(client))
  const [view, setView] = useState<"masters" | "hidden" | "raws" | "candidates">(search.view === "raws" ? "raws" : "masters")
  const [refusal, setRefusal] = useState<string | null>(null)
  const [importing, setImporting] = useState(false)
  const [versionOf, setVersionOf] = useState<VersionTarget | null>(null)
  const [importNotice, setImportNotice] = useState<string | null>(null)
  const [query, setQuery] = useState("")
  const matches = (row: Master) => masterName(row).toLowerCase().includes(query.trim().toLowerCase())
  const all = (masters.data ?? []).filter((row) => row.input.form === "master")
  const hidden = (hiddenMasters.data ?? []).filter((row) => row.input.form === "master")
  const showingHidden = view === "hidden"
  const list = showingHidden ? hiddenMasters : masters
  const rows = (showingHidden ? hidden : all).filter(matches)
  const open = showingHidden ? undefined : rows.find((row) => masterId(row) === search.master)
  const usage = useMasterUsage(open)
  // shortcut: the review hashes every file, so it is read on open; move it behind the action when the confirmation can load its own summary.
  const trashReview = useQuery({ ...libraryQuery("calibrationTrashMasterReview", open ? masterId(open) : ""), enabled: open !== undefined, retry: false })
  // A Hide or Restore is never patched into the rows: a success and a refusal both read the lists again, so a row another client already changed shows what the library holds.
  const settle = async <T,>(write: () => Promise<ActionResult<T>>): Promise<ActionResult<T>> => {
    const result = await homeWrite(client, write)
    if (!result.ok) await invalidateLibraryReads(client)
    return result
  }
  const setMaster = (id: string | undefined) => {
    setRefusal(null)
    void navigate({ to: "/calibration", search: id ? { master: id } : {}, replace: true })
  }
  const hide = (master: Master): Action => {
    // What this dialog shows, kept from when it opened and replaced by each fresh read; the sessions and Projects the user has seen.
    const shown = { current: usage.holders }
    return {
      id: "hide-master",
      label: m.calibration_hide_master(),
      // Hide waits for the backend's usage of every version, so the confirmation names every session it releases.
      unavailable: usage.ready ? undefined : { action: m.calibration_hide_master(), reason: usage.error ? readError(m, usage.error) : m.common_loading(), blockers: [] },
      confirm: { title: m.calibration_hide_master_title({ name: masterName(master) }), summary: () => (shown.current.size ? [...shown.current.values()].join(", ") : undefined), confirm: { label: m.calibration_hide_master() } },
      run: async () => {
        // The dialog keeps this action from when it opened, so Confirm and Retry read the usage again. A failed read rejects and writes nothing. A holder the dialog did not show is added to the dialog and nothing is written until the next Confirm.
        const [fresh, sessions] = await Promise.all([client.fetchQuery({ ...libraryQuery("calibrationMasterUse", masterId(master)), staleTime: 0 }), client.fetchQuery({ ...allSessionsQuery(null), staleTime: 0 })])
        const held = holdersOf(fresh, new Map(sessions.map((s) => [s.session.id, sessionLabel(m, s.session)])))
        const unseen = [...held.keys()].some((key) => !shown.current.has(key))
        shown.current = held
        if (unseen) return { ok: false, failure: { source: "library", command: "calibrationMasterUse", error: CHANGED_ELSEWHERE } }
        const result = await settle(() => library.calibrationHideMaster(masterId(master)))
        setRefusal(refusalNotice(m, result))
        return result
      },
    }
  }
  // Move to Trash (CAL-FR-17): the review (files, SHA-256, pinned sessions) is read while the master is open; Confirm reads it again and writes only when its digest is unchanged.
  const trashMaster = (master: Master): Action => {
    const label = m.common_move_to_trash()
    const review = trashReview.data
    if (!review) {
      const failure = failureOf(trashReview.error)
      const reason = (failure?.source === "library" ? masterRefusalText(m, failure.error.masterRefusal) : null) ?? (trashReview.error ? readError(m, trashReview.error) : m.common_loading())
      return { id: "trash-master", label, run: async () => ({ ok: false, failure: { source: "library", command: "calibrationTrashMasterReview", error: CHANGED_ELSEWHERE } }), unavailable: { action: label, reason, blockers: [] } }
    }
    // CAL-FR-17: each file with its identity and SHA-256; a file the OS Trash cannot take is flagged and holds the confirmation (OS Trash only, no other route).
    const unsupported = review.files.filter((file) => file.support.support === "unsupported")
    const rows: FileRow[] = review.files.map((file) => ({ file: nameText(file.path), from: pathText(file.path), action: "trash", size: file.sizeBytes, sha256: file.sha256, status: file.support.support === "unsupported" ? { label: m.reason_trash_unsupported() } : undefined }))
    // CAL-AC-20: the sessions the master is pinned on, by name.
    const names = review.sessions.map((id) => usage.rows.find((row) => row.id === id)?.label ?? id)
    const summary = [m.calibration_trash_master_summary({ count: formatCount(review.files.length), sessions: formatCount(review.sessions.length) }), names.length ? m.calibration_sessions_need_again({ count: formatCount(names.length), sessions: names.join(", ") }) : ""].filter(Boolean).join(" ")
    return {
      id: "trash-master",
      label,
      confirm: {
        title: m.run_trash_title({ name: masterName(master) }),
        summary,
        groups: [{ label: m.import_column_files(), rows, defaultOpen: true }],
        blocked: unsupported.length ? { action: label, reason: m.calibration_trash_master_unsupported({ count: formatCount(unsupported.length) }), blockers: unsupported.map((file) => ({ label: pathText(file.path) })) } : undefined,
        confirm: { label, kind: "destructive" },
      },
      run: async (): Promise<ActionResult<unknown>> => {
        const fresh = await client.fetchQuery({ ...libraryQuery("calibrationTrashMasterReview", masterId(master)), staleTime: 0 })
        if (fresh.digest !== review.digest) {
          await invalidateLibraryReads(client)
          return { ok: false, failure: { source: "library", command: "calibrationTrashMasterReview", error: CHANGED_ELSEWHERE } }
        }
        const result = await settle(() => library.calibrationTrashMaster(masterId(master), review.digest))
        setRefusal(refusalNotice(m, result) ?? (result.ok && result.data.remaining.length ? m.calibration_trash_master_partial({ moved: formatCount(result.data.moved.length), left: formatCount(result.data.remaining.length) }) : null))
        if (result.ok && !result.data.remaining.length) setMaster(undefined)
        return result
      },
    }
  }
  const restore = (row: Master): Action => ({
    id: `restore-${masterId(row)}`,
    label: m.verb_restore(),
    run: async () => {
      const result = await settle(() => library.calibrationRestoreMaster(masterId(row)))
      setRefusal(refusalNotice(m, result))
      return result
    },
  })
  const resolve = (master: Master): MenuItem[] =>
    master.cameraConflict.map((choice) => ({
      id: `resolve-${masterId(master)}-${choice.cameraId}`,
      label: m.calibration_resolve_camera({ camera: choice.name }),
      hint: m.calibration_resolve_camera_hint({ camera: choice.name }),
      run: async () => {
        const result = await settle(() => library.calibrationResolveMasterCamera(masterId(master), choice.cameraId))
        setRefusal(refusalNotice(m, result))
        return result
      },
    }))
  const views = {
    label: m.calibration_views(),
    value: view,
    onChange: (id: string) => {
      setView(id === "hidden" ? "hidden" : id === "raws" ? "raws" : id === "candidates" ? "candidates" : "masters")
      setRefusal(null)
    },
    items: [
      { id: "masters", label: m.calibration_masters(), count: masters.data ? all.length : undefined },
      { id: "hidden", label: m.calibration_hidden(), count: hiddenMasters.data ? hidden.length : undefined },
      { id: "candidates", label: m.calibration_candidates() },
      { id: "raws", label: m.calibration_raw_sets() },
    ],
  }
  if (view === "raws") return <RawSetsPage views={views} toStackOnly={search.filter === "to-stack"} />
  if (view === "candidates") return <CandidatesPage views={views} />
  const notice: PageNotice | null = refusal ? { tone: "warning", title: refusal } : usage.error ? { tone: "warning", title: readError(m, usage.error) } : importNotice ? { tone: "info", title: importNotice } : null
  const importMasters: Action = { id: "import-masters", label: m.calibration_import_masters(), opensDialog: true, run: () => { setImportNotice(null); setImporting(true) } }
  const addVersion = (master: Master): Action => ({ id: "add-version", label: m.calibration_add_version(), opensDialog: true, run: () => { setImportNotice(null); setVersionOf({ id: masterId(master), name: masterName(master) }) } })
  const columns: Column<Master>[] = [
    { id: "master", header: m.calibration_master(), rowHeader: true, truncate: true, truncateMin: "name", sortValue: masterName, cell: masterName },
    { id: "kind", header: m.calibration_column_kind(), sortValue: (r) => r.kind, cell: (r) => kindLabel(m, r.kind) },
    { id: "camera", header: m.calibration_key_camera(), sortValue: cameraText, cell: (r) => (r.cameraConflict.length ? <TipText text={cameraText(r)} tip={m.calibration_camera_conflict_hint()} /> : cameraText(r) || "–") },
    { id: "frames", header: m.calibration_frames(), align: "right", sortValue: (r) => r.master?.stackCount ?? 0, cell: (r) => (r.master?.stackCount != null ? formatCount(r.master.stackCount) : "–") },
    { id: "age", header: m.calibration_age(), sortValue: (r) => r.ageDays ?? -1, cell: (r) => (r.old && r.ageDays != null ? <MasterAgeBadge ageDays={r.ageDays} /> : "–") },
    { id: "availability", header: m.session_column_availability(), sortValue: (r) => r.state.availability, cell: (r) => <StatusBadge kind="availability" value={availabilityValue(r.state.availability)} /> },
  ]
  return (
    <>
    <ImportMastersDialog open={importing} onOpenChange={setImporting} onSettled={setImportNotice} />
    <ImportMastersDialog open={versionOf !== null} onOpenChange={(next) => !next && setVersionOf(null)} onSettled={setImportNotice} target={versionOf ?? undefined} />
    <ListPage
      title={m.nav_calibration()}
      summary={masters.data ? m.calibration_masters_count({ count: all.length }) : undefined}
      actions={[importMasters]}
      notice={notice}
      views={views}
      table={{
        label: showingHidden ? m.calibration_hidden_masters() : m.calibration_masters(),
        rows,
        columns,
        columnsId: "calibration-masters",
        getRowId: masterId,
        rowLabel: masterName,
        activeRowId: open ? masterId(open) : null,
        onRowClick: showingHidden ? undefined : (row) => setMaster(masterId(row)),
        primaryRowAction: showingHidden ? restore : undefined,
        rowActions: showingHidden ? undefined : resolve,
        loading: list.isPending,
        error: list.error ? { message: readError(m, list.error), onRetry: () => void list.refetch() } : undefined,
        toolbar: { search: { label: m.calibration_filter_label(), placeholder: m.calibration_filter_placeholder(), value: query, onChange: setQuery }, matchCount: rows.length },
        empty: showingHidden ? <EmptyState icon={EyeOff} title={m.calibration_nothing_hidden()} action={null} /> : <EmptyState icon={SlidersHorizontal} title={m.calibration_no_masters()} action={null} />,
      }}
      detail={
        open
          ? {
              dockId: "calibration-masters",
              title: masterName(open),
              status: <StatusBadge kind="availability" value={availabilityValue(open.state.availability)} />,
              actions: [hide(open), trashMaster(open)],
              content: <MasterDetail master={open} addVersion={addVersion(open)} usage={usage} names={new Map(all.map((row) => [masterId(row), masterName(row)]))} />,
              onClose: () => setMaster(undefined),
            }
          : null
      }
    />
    </>
  )
}

interface SessionRow {
  id: string
  label: string
  night: string | null
  admission: SessionAdmission_Serialize | undefined
  readError: unknown
}

function noKind(m: Messages, kind: InputKind): string {
  return kind === "dark" ? m.calibration_no_darks() : kind === "flat" ? m.calibration_no_flats() : m.calibration_no_bias()
}

/** The light sessions with their admissions, and the ones pinned to `master`; read only while a master is open. */
function useMasterUsage(master: Master | undefined) {
  const m = useMessages()
  const sessions = useQuery({ ...allSessionsQuery(null), enabled: master !== undefined })
  // The library's own answer for every version of the master: what Hide refuses on and releases.
  const use = useQuery({ ...libraryQuery("calibrationMasterUse", master ? masterId(master) : ""), enabled: master !== undefined })
  const admissions = useQueries({ queries: master ? (sessions.data ?? []).map((s) => admissionQuery(s.session.id)) : [] })
  const rows: SessionRow[] = (sessions.data ?? []).map((s, i) => ({ id: s.session.id, label: sessionLabel(m, s.session), night: keyParts(s.session.key).night, admission: admissions[i]?.data, readError: admissions[i]?.error }))
  const pinOf = (row: SessionRow) => (master ? row.admission?.calibration[master.kind] : undefined)
  const usesThis = (row: SessionRow) => {
    const pin = pinOf(row)
    return pin?.state === "pinned" && pin.target.input.form === "master" && master !== undefined && pin.target.input.masterId === masterId(master)
  }
  const labels = new Map(rows.map((row) => [row.id, row.label]))
  // Hide is offered once both reads settled and neither is being read again, so its confirmation never shows a partial or older answer.
  const ready = use.isSuccess && !use.isFetching && sessions.isSuccess
  const pinned = ready ? holdersOf(use.data, labels) : new Map<string, string>()
  return { sessions, error: use.error ?? sessions.error, ready, holders: pinned, rows, pinOf, usesThis, usedBy: rows.filter(usesThis) }
}
type MasterUsage = ReturnType<typeof useMasterUsage>

function MasterDetail({ master, addVersion, names, usage }: { master: Master; addVersion: Action; names: ReadonlyMap<string, string>; usage: MasterUsage }) {
  const m = useMessages()
  const client = useQueryClient()
  const { sessions, rows, pinOf, usesThis, usedBy } = usage
  const source = (input: { form: string; masterId?: string }) => (input.form === "master" ? (names.get(input.masterId ?? "") ?? m.calibration_master()) : m.calibration_raw_set())
  const current = (row: SessionRow): string => {
    if (row.readError) return readError(m, row.readError)
    const pin = pinOf(row)
    if (!pin) return "–"
    switch (pin.state) {
      case "pinned":
        return source(pin.target.input)
      case "suggested":
        return m.calibration_choices_offer_suggested({ source: source(pin.target.input) })
      case "declined":
        return noKind(m, master.kind)
      case "unresolved":
        return row.admission?.calibration.matchingPending ? m.calibration_choice_waiting() : m.calibration_none_assigned()
    }
  }
  const assign = (row: SessionRow): Action | null => {
    const admission = row.admission
    if (!admission || master.input.form !== "master") return null
    if (usesThis(row))
      return {
        id: `unassign-${row.id}`,
        label: m.calibration_unassign(),
        run: () => homeWrite(client, () => library.calibrationUnassign(row.id, master.kind, admission.calibration.generation)),
      }
    const input = master.input
    const masterRef = { form: "master" as const, masterId: input.masterId, revision: input.revision }
    return {
      id: `assign-${row.id}`,
      label: m.calibration_assign(),
      unavailable: undefined,
      // The offer is read now, never taken from an earlier list. Clean: written with no cautions. Cautioned: reviewed first (the session page's flow), and written with exactly the cautions the review showed.
      run: async () => {
        const offer = await freshOffer(row, masterRef)
        if (!offer || offer.cautions.length === 0) return write(row.id, masterRef, admission.calibration.generation, offer?.cautions ?? [])
        setReviewing({ row: choiceRow(row, admission.calibration.generation), offer: choice(row, offer) })
      },
    }
  }
  const write = (sessionId: string, target: InputRef, expected: number, cautions: MatchOffer_Serialize["cautions"]): Promise<ActionResult<unknown>> =>
    homeWrite(client, () => library.calibrationReassign(sessionId, master.kind, target, expected, cautions))
  const candidatesOf = (sessionId: string) => client.fetchQuery({ ...libraryQuery("calibrationCandidates", sessionId, master.kind), staleTime: 0 })
  const freshOffer = async (row: SessionRow, target: InputRef) => (await candidatesOf(row.id)).find((o) => inputKey(o.target.input) === inputKey(target))
  const choice = (row: SessionRow, offer: MatchOffer_Serialize) => offerChoices(master.kind, null, [offer], row.night, () => msg("calibration_raw_set"))[0]!
  // Only a carrier for the review dialog: it reads the session, the kind and the generation, never the row's own state.
  const choiceRow = (row: SessionRow, generation: number): CalibrationChoiceRow => ({ sessionId: row.id, revision: generation, session: verbatim(row.label), sessionLink: null, kind: master.kind, choice: { state: "waiting" }, source: null, sourceLink: null, health: "ok", offers: [] })
  const [reviewing, setReviewing] = useState<Reviewing | null>(null)
  // shortcut: the review dialog's focus-back target (a row of the session list) is not wired, so focus returns to the dialog's trigger; wire it when the table takes a ref.
  const table = useRef<HTMLDivElement>(null)
  // The offers the open review is read against, so a list that changed under it is shown again before anything is written.
  const reviewed = reviewing?.row.sessionId
  const live = useQuery({ ...libraryQuery("calibrationCandidates", reviewed ?? "", master.kind), enabled: reviewed !== undefined })
  const reviewRows: CalibrationChoiceRow[] = reviewing ? [{ ...reviewing.row, offers: offerChoices(master.kind, null, live.data ?? [], rows.find((r) => r.id === reviewing.row.sessionId)?.night ?? null, () => msg("calibration_raw_set")) }] : []
  // The exact offer the user reviewed: refused when it is gone or its cautions changed, never swapped for the newest list.
  const pickReviewed = async (pick: { sessionId: string; expectRevision: number; offerKey: string; cautionKey: string }): Promise<ActionResult<unknown>> => {
    const offer = (await candidatesOf(pick.sessionId)).find((o) => inputKey(o.target.input) === pick.offerKey)
    if (!offer || cautionKey(offer.cautions) !== pick.cautionKey) return goneOffer(pick.sessionId, pick.expectRevision)
    return write(pick.sessionId, offer.target.input, pick.expectRevision, offer.cautions)
  }
  return (
    <>
      <KeyValueList
        items={[
          { label: m.calibration_column_kind(), value: kindLabel(m, master.kind) },
          { label: m.calibration_key_camera(), value: master.group.camera ?? "–" },
          { label: m.calibration_frames(), value: master.master?.stackCount != null ? formatCount(master.master.stackCount) : "–" },
          { label: m.calibration_used_by(), value: usedBy.length ? usedBy.map((row) => row.label).join(", ") : "–" },
        ]}
      />
      <MasterVersions masterId={masterId(master)} />
      <div>
        <ActionButton action={addVersion} size="default" />
      </div>
      <Section title={m.calibration_assign_to_session()}>
      <BoxTable
        label={m.calibration_assign_to_session()}
        rows={rows}
        columns={[
          { id: "session", header: m.calibration_session(), rowHeader: true, truncate: true, sortValue: (row: SessionRow) => row.label, cell: (row: SessionRow) => row.label },
          { id: "current", header: m.calibration_current(), sortValue: current, cell: current },
        ]}
        getRowId={(row) => row.id}
        rowLabel={(row) => row.label}
        primaryRowAction={assign}
        loading={sessions.isPending}
        error={sessions.error ? { message: readError(m, sessions.error), onRetry: () => void sessions.refetch() } : undefined}
        empty={m.sessions_empty_all()}
      />
      </Section>
      <ReviewPick reviewing={reviewing} rows={reviewRows} name={(r) => kindLabel(m, r.kind)} onReview={setReviewing} onClose={() => setReviewing(null)} onPick={pickReviewed} table={table} />
    </>
  )
}
