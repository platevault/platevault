/**
 * S12 Session (`/sessions/$sessionId`; LIB-FR-04, LIB-FR-16, LIB-FR-23,
 * LIB-FR-24): one library light session's facts as a DetailPage, or its
 * intake as a StepPage with `?step=` (session-intake.tsx).
 *
 * The detail shows the session's facts (session-facts.tsx), where intake
 * stands (Target, rig, review) as the library's admission reads it, the
 * session's darks, flats and bias pins
 * with the evidence each was matched on (session-calibration.tsx),
 * its frames and their effective values. The Session ▾ menu offers Edit…,
 * Correct metadata… (correct-metadata.tsx), Add to Project…, Create Project…
 * (the New Project sheet prefilled with the session's confirmed Target and
 * rig; the session is not added) and Reveal (selects the first frame). A session a * regroup replaced reads so, with links to its successors: it takes no
 * write, since every write names the revision it read.
 */
import { useParams, useSearch } from "@tanstack/react-router"
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Layers, ListChecks, PencilLine } from "lucide-react"
import { type ReactNode, useState } from "react"
import { type ApplicableQuality, type Asset_Serialize, failureOf, library, type LibrarySession_Serialize, type SessionAdmission_Serialize, type SessionMember } from "@/api/ipc"
import type { SessionIntakeProps } from "@/app/shell-contract"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Column, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { ActionError, DetailSkeleton, EmptyState, Notice, type PageNotice } from "@/components/app/feedback"
import { useFollowLink, CurrentLink } from "@/components/app/links"
import { StatusBadge } from "@/components/app/status"
import { ReadinessBadge } from "@/components/domain/readiness-badge"
import { DetailPage } from "@/components/templates/detail-page"
import { formatCount, formatDateTime, formatExposure } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { AddToProjectDialog } from "./add-to-project"
import { createProjectLink } from "./create-project"
import { CorrectMetadataDialog } from "./correct-metadata"
import { EditSessionDialog } from "./edit-session"
import { readFailureText } from "@/components/app/run-result"
import { admissionQuery, holdingProjectsQuery, homeWrite, locationsQuery, rigQuery, sessionQuery } from "./queries"
import { sessionRevealTarget } from "./session-folders"
import { INTAKE_STEPS, type IntakeStep, SessionIntake, confirmedTarget, expectedSession } from "./session-intake"
import { SessionCalibration } from "./session-calibration"
import { sessionFacts } from "./session-facts"
import { admissionReadiness } from "./words"
import { sessionLabel } from "@/components/domain/session-label"
import { nameText, pathText } from "@/lib/path-text"

function stepOf(value: string | undefined): IntakeStep | null {
  return INTAKE_STEPS.find((step) => step === value) ?? null
}

/** The session page: its detail, or its intake on `?step=`. The router hands it the review body (`SessionIntakeProps`). */
export function SessionPage({ review, unknownFilters }: SessionIntakeProps) {
  const m = useMessages()
  const { sessionId = "" } = useParams({ strict: false }) as { sessionId?: string }
  const search = useSearch({ strict: false }) as { step?: string }
  const session = useQuery(sessionQuery(sessionId))
  const admission = useQuery(admissionQuery(sessionId))
  const failure = failureOf(session.error)
  const retry = () => void Promise.all([session.refetch(), admission.refetch()])
  // The whole page gives way only while either read has nothing to show; a failed re-read keeps the page and its draft.
  if (!session.data || !admission.data) {
    if (failure?.source === "library" && failure.error.code === "not_found") return <EmptyState icon={Layers} title={m.session_missing_title()} titleAs="h1" action={null} />
    const error = session.error ?? admission.error
    if (error) return <EmptyState icon={Layers} title={readFailureText(m, error)} titleAs="h1" action={<ActionButton action={{ id: "retry", label: m.verb_retry(), run: retry }} />} />
    return <DetailSkeleton label={m.common_loading()} />
  }
  const error = session.error ?? admission.error
  const refreshError = error ? <ActionError message={readFailureText(m, error)} onRetry={retry} /> : null
  // A replaced session takes no write and its review reads fail as invalid input, so it stays on the detail, whose notice links the successors.
  const replaced = admission.data.intake.superseded || session.data.detail.summary.successors.length > 0
  const step = replaced ? null : stepOf(search.step)
  // Keyed by session, so the pickers start from this session's own values.
  if (step) return <SessionIntake key={sessionId} session={session.data} admission={admission.data} viewing={step} review={review} refreshError={refreshError} />
  return <SessionDetail session={session.data} admission={admission.data} refreshError={refreshError} unknownFilters={unknownFilters} />
}

/** The successors of a session a regroup replaced: it reads as history, and each write names a current one. */
function supersededNotice(m: Messages, session: LibrarySession_Serialize, admission: SessionAdmission_Serialize, follow: (link: { to: string; params?: Record<string, string> }) => void): PageNotice | null {
  const successors = session.detail.summary.successors
  if (!admission.intake.superseded && successors.length === 0) return null
  return {
    tone: "warning",
    title: m.session_replaced_title(),
    detail: m.session_replaced_detail({ count: successors.length }),
    actions: successors.length > 0 ? (
      <>
        {successors.map((id, i) => (
          <ActionButton key={id} action={{ id: `successor-${id}`, label: m.session_open_successor({ n: i + 1 }), run: () => follow({ to: "/sessions/$sessionId", params: { sessionId: id } }) }} />
        ))}
      </>
    ) : null,
  }
}

function SessionDetail({ session, admission, refreshError, unknownFilters: UnknownFilters }: { session: LibrarySession_Serialize; admission: SessionAdmission_Serialize; refreshError: ReactNode } & Pick<SessionIntakeProps, "unknownFilters">) {
  const m = useMessages()
  const follow = useFollowLink()
  const [correcting, setCorrecting] = useState(false)
  const [adding, setAdding] = useState(false)
  const [editing, setEditing] = useState(false)
  const { summary, assets } = session.detail
  const label = sessionLabel(m, summary.session)
  const { intake } = admission
  const rig = useQuery({ ...rigQuery(intake.rigId ?? ""), enabled: intake.rigId !== null })
  const target = confirmedTarget(session)
  const holding = useQuery(holdingProjectsQuery(summary.session.id)).data ?? []
  const locations = useQuery({ ...locationsQuery(), enabled: summary.availability !== "trashed" }).data
  const trashed = summary.availability === "trashed"
  const superseded = admission.intake.superseded || summary.successors.length > 0
  const readiness = admissionReadiness(admission)
  // J04 S6: one Reveal selects the first frame's file (its root when that frame is missing); a Trashed session's frames sit in the OS Trash, and a root known offline or in identity conflict is no source.
  const revealTarget = trashed ? null : sessionRevealTarget(assets, (locations ?? []).map((state) => state.location))
  const revealItems: MenuItem[] = revealTarget ? [{ id: "reveal", label: m.session_reveal(), run: () => library.libraryReveal(revealTarget) }] : []
  const intakeLink = (step: IntakeStep) => ({ to: "/sessions/$sessionId", params: { sessionId: summary.session.id }, search: { step } })
  const review: Action = { id: "review", label: m.session_review_frames(), icon: ListChecks, kind: readiness === "needs_review" ? "primary" : "standard", run: () => follow(intakeLink("review")) }
  const menu: MenuItem[] = [
    ...(superseded || trashed ? [] : [
      { id: "edit", label: m.session_edit(), icon: PencilLine, opensDialog: true, run: () => setEditing(true) },
      { id: "correct", label: m.session_correct_metadata(), icon: PencilLine, opensDialog: true, run: () => setCorrecting(true) },
      { id: "add-to-project", label: m.session_add_to_project(), opensDialog: true, run: () => setAdding(true) },
      { id: "create-project", label: m.newproject_create(), hint: m.session_create_project_hint(), opensDialog: true, run: () => follow(createProjectLink(target, intake.rigId)) },
    ]),
    ...revealItems,
  ]
  // LIB-FR-07/09: an unreadable folder keeps its last-observed values; say so rather than let them pass as verified.
  // A Trashed session is history too (064 inventory rule): never "readable now". The row labels folder access only; quality decisions stay history until reconfirmed (LIB-FR-09).
  const observedOnly = summary.availability !== "available"
  const basis = !observedOnly ? m.session_basis_verified() : summary.lastObservedAt ? m.session_basis_observed({ date: formatDateTime(summary.lastObservedAt) }) : m.session_basis_observed_unknown()
  const intakeItems = [
    { label: m.session_basis_label(), value: basis },
    { label: m.sessions_column_target(), value: target ? target.designation : m.session_no_target() },
    { label: m.sessions_column_rig(), value: intake.rigId ? (rig.data?.equipment.name ?? "–") : m.session_no_rig() },
    {
      label: m.sessions_column_review(),
      value: intake.reviewFinished && intake.unreviewedFrames === 0 ? m.status_done() : m.session_frames_unreviewed({ count: intake.unreviewedFrames, frames: formatCount(intake.unreviewedFrames) }),
    },
    ...(intake.changedFrames > 0 ? [{ label: m.status_changed_content(), value: formatCount(intake.changedFrames) }] : []),
    ...(holding.length > 0
      ? [{
          label: m.project_noun(),
          value: holding.map((p, i) => (
            <span key={p.id}>
              {i > 0 ? ", " : null}
              <CurrentLink to="/projects/$projectId" params={{ projectId: p.id }} className="underline underline-offset-2">
                {p.name}
              </CurrentLink>
            </span>
          )),
        }]
      : []),
  ]
  const intakeActions: Action[] = superseded || trashed ? [] : [
    { id: "target", label: target ? m.session_change_target() : m.session_choose_target(), run: () => follow(intakeLink("target")) },
    { id: "rig", label: intake.rigId ? m.session_change_rig() : m.session_choose_a_rig(), run: () => follow(intakeLink("rig")) },
  ]
  return (
    <>
      <DetailPage
        path={[{ label: m.nav_sessions(), link: { to: "/sessions" } }]}
        title={label}
        status={<ReadinessBadge readiness={readiness} unreviewed={intake.unreviewedFrames} trashed={trashed} />}
        statusFeedback={refreshError}
        actions={superseded || trashed ? [] : [review]}
        menu={menu.length > 0 ? { label: m.session_label(), items: menu } : undefined}
        notice={supersededNotice(m, session, admission, follow) ?? (trashed ? { tone: "warning", title: m.session_in_os_trash() } : null)}
        sections={[
          { id: "facts", title: m.session_details(), content: <KeyValueList items={sessionFacts(m, session)} columns={2} /> },
          { id: "intake", title: m.session_intake(), actions: intakeActions, content: (
              <>
                {observedOnly ? <Notice tone="warning" title={m.session_observed_notice_title()} /> : null}
                <KeyValueList items={intakeItems} columns={2} />
                {UnknownFilters && intake.rigId && !superseded && !trashed ? <UnknownFilters rigId={intake.rigId} sessionId={summary.session.id} /> : null}
              </>
            ),
          },
          { id: "notes", title: m.newproject_notes(), content: summary.session.notes ?? "–" },
          { id: "calibration", title: m.nav_calibration(), flush: true, content: <SessionCalibration session={session} admission={admission} label={label} /> },
          { id: "frames", title: m.sessions_column_frames(), count: assets.length, flush: true, content: <FramesTable assets={assets} members={session.detail.members} canSolve={!superseded && !trashed} /> },
        ]}
      />
      {editing ? <EditSessionDialog session={session} onClose={() => setEditing(false)} /> : null}
      <CorrectMetadataDialog session={session} open={correcting} onOpenChange={setCorrecting} />
      {adding ? <AddToProjectDialog session={expectedSession(session)} target={target} sessionName={label} open onOpenChange={setAdding} /> : null}
    </>
  )
}

const QUALITY: Record<Asset_Serialize["quality"], "unreviewed" | "usable" | "unusable"> = { unreviewed: "unreviewed", usable: "usable", unusable: "unusable" }

type FrameQuality = { value: "unreviewed" | "usable" | "unusable" | "changed-content" | "verification-pending"; previous: Asset_Serialize["quality"] | null }

/** The frame's applicable quality from its own copy (Asset::applicable_quality): a decision whose bytes changed or whose rehash is unfinished reads so, with the decision it held. */
function frameQuality(asset: Asset_Serialize, applicable: ApplicableQuality | undefined): FrameQuality {
  if (typeof applicable === "object" && applicable !== null) {
    if (applicable.changed_content) return { value: "changed-content", previous: applicable.changed_content.previous }
    if (applicable.verification_pending) return { value: "verification-pending", previous: applicable.verification_pending.previous }
  }
  return { value: QUALITY[asset.quality], previous: null }
}

function FramesTable({ assets, members, canSolve }: { assets: Asset_Serialize[]; members: SessionMember[]; canSolve: boolean }) {
  const m = useMessages()
  const client = useQueryClient()
  const [selected, setSelected] = useState<string[]>([])
  const [note, setNote] = useState<string | null>(null)
  // Plate solve: frames that cannot be solved stay unknown; the page says how many were.
  const solve = async (ids: string[]) => {
    const result = await homeWrite(client, () => library.plateSolveFrames(ids))
    if (result.ok) {
      const { solved, refused } = result.data
      setNote(solved.length > 0 ? m.plate_solve_result({ solved: solved.length, total: ids.length }) : refused !== null ? m.plate_solve_refused() : m.plate_solve_none())
      setSelected([])
    }
    return result
  }
  const applicable = new Map<string, ApplicableQuality>()
  for (const member of members) for (const [id, quality] of Object.entries(member.copyQualities)) applicable.set(id, quality)
  const qualityWord = (q: Asset_Serialize["quality"]) => (q === "usable" ? m.status_usable() : q === "unusable" ? m.status_unusable() : m.status_unreviewed())
  const frameWord = (v: FrameQuality["value"]) => (v === "changed-content" ? m.status_changed_content() : v === "verification-pending" ? m.status_verification_pending() : qualityWord(v))
  const columns: Column<Asset_Serialize>[] = [
    { id: "file", header: m.session_column_file(), rowHeader: true, truncate: true, sortValue: (a) => pathText(a.relativePath), cell: (a) => nameText(a.relativePath) },
    { id: "filter", header: m.run_field_filter(), sortValue: (a) => a.effective.filter, cell: (a) => a.effective.filter ?? "–" },
    { id: "exposure", header: m.session_column_exposure(), align: "right", sortValue: (a) => a.effective.exposureSeconds, cell: (a) => (a.effective.exposureSeconds !== null ? formatExposure(a.effective.exposureSeconds) : "–") },
    {
      id: "quality",
      header: m.session_column_quality(),
      sortValue: (a) => frameQuality(a, applicable.get(a.id)).value,
      cell: (a) => {
        const q = frameQuality(a, applicable.get(a.id))
        // LIB-FR-09: a frame that is not readable now shows its decision as last observed.
        const label = a.availability === "available" ? undefined : m.session_quality_last_observed({ quality: frameWord(q.value) })
        return <StatusBadge kind="quality" value={q.value} label={label} tip={q.previous ? m.session_quality_was({ quality: qualityWord(q.previous) }) : undefined} />
      },
    },
    { id: "last-observed", header: m.sessions_trashed_observed(), sortValue: (a) => a.lastObservedAt, cell: (a) => (a.lastObservedAt ? formatDateTime(a.lastObservedAt) : "–") },
    { id: "last-verified", header: m.session_column_last_verified(), sortValue: (a) => a.lastVerifiedAt ?? null, cell: (a) => (a.lastVerifiedAt ? formatDateTime(a.lastVerifiedAt) : "–") },
    {
      id: "availability",
      header: m.session_column_availability(),
      sortValue: (a) => a.availability,
      cell: (a) => <StatusBadge kind="availability" value={a.availability === "available" ? "online" : a.availability === "missing" ? "absent" : a.availability === "offline" ? "offline" : a.availability === "retired" ? "retired" : "unreadable"} />,
    },
  ]
  return (
    <>
      {note ? <Notice tone="info" title={note} /> : null}
      <DataTable
        label={m.sessions_column_frames()}
        rows={assets}
        columns={columns}
        getRowId={(a) => a.id}
        rowLabel={(a) => nameText(a.relativePath)}
        scroll="none"
        empty={m.session_none()}
        selection={canSolve ? { selected, onChange: setSelected, rowLabel: (a) => nameText(a.relativePath) } : undefined}
        rowActions={canSolve ? (a) => [{ id: `plate-solve-${a.id}`, label: m.plate_solve_action(), run: () => solve([a.id]) }] : undefined}
        batchActions={canSolve ? (ids) => [{ id: "plate-solve", label: m.plate_solve_action(), run: () => solve(ids) }] : undefined}
      />
    </>
  )
}
