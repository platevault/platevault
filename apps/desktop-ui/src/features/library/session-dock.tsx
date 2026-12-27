/**
 * A Sessions row's docked detail (063 FR-028, J04 S4): the session's facts,
 * its calibration pins and its notes in the page's DetailPanel, beside the
 * list. Review frames and the session's page are links out; Edit…, Correct
 * metadata… and Add to Project… open dialogs. Closing the panel changes
 * nothing.
 */
import { useQuery } from "@tanstack/react-query"
import { PencilLine } from "lucide-react"
import { type ReactNode, useId, useState } from "react"
import { Section } from "@/components/app/page"
import { useMessages } from "@/app/preferences"
import type { Action, MenuItem } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { ActionError, DetailSkeleton } from "@/components/app/feedback"
import { useFollowLink } from "@/components/app/links"
import { ReadinessBadge } from "@/components/domain/readiness-badge"
import { sessionLabel } from "@/components/domain/session-label"
import type { PageDetail } from "@/components/templates/detail-panel"
import { AddToProjectDialog } from "./add-to-project"
import { CorrectMetadataDialog } from "./correct-metadata"
import { createProjectLink } from "./create-project"
import { EditSessionDialog } from "./edit-session"
import { readFailureText } from "@/components/app/run-result"
import { admissionQuery, sessionQuery } from "./queries"
import { SessionCalibration } from "./session-calibration"
import { sessionFacts } from "./session-facts"
import { confirmedTarget, expectedSession } from "./session-intake"
import { admissionReadiness } from "./words"

/** The open session's detail for the Sessions page (`null` while none is open), and the dialogs it opens. */
export function useSessionDetail(sessionId: string | null, fallbackTitle: string, onClose: () => void): { detail: PageDetail | null; dialogs: ReactNode } {
  const m = useMessages()
  const follow = useFollowLink()
  const ids = useId()
  const [dialog, setDialog] = useState<"edit" | "correct" | "add" | null>(null)
  const session = useQuery({ ...sessionQuery(sessionId ?? ""), enabled: sessionId !== null })
  const admission = useQuery({ ...admissionQuery(sessionId ?? ""), enabled: sessionId !== null })
  if (sessionId === null) return { detail: null, dialogs: null }
  const read = session.data && admission.data ? { session: session.data, admission: admission.data } : null
  const error = session.error ?? admission.error
  const retry = () => void Promise.all([session.refetch(), admission.refetch()])
  const summary = read?.session.detail.summary
  const trashed = summary?.availability === "trashed"
  const superseded = read ? read.admission.intake.superseded || read.session.detail.summary.successors.length > 0 : false
  const link = (search?: { step: string }) => follow({ to: "/sessions/$sessionId", params: { sessionId }, search })
  const actions: Action[] = [
    ...(read && !superseded && !trashed ? [{ id: "review", label: m.session_review_frames(), run: () => link({ step: "review" }) }] : []),
    { id: "open", label: m.project_open_session(), run: () => link() },
  ]
  const menu: MenuItem[] = !read || superseded || trashed ? [] : [
    { id: "edit", label: m.session_edit(), icon: PencilLine, opensDialog: true, run: () => setDialog("edit") },
    { id: "correct", label: m.session_correct_metadata(), icon: PencilLine, opensDialog: true, run: () => setDialog("correct") },
    { id: "add-to-project", label: m.session_add_to_project(), opensDialog: true, run: () => setDialog("add") },
    { id: "create-project", label: m.newproject_create(), hint: m.session_create_project_hint(), opensDialog: true, run: () => follow(createProjectLink(confirmedTarget(read.session), read.admission.intake.rigId)) },
  ]
  const label = summary ? sessionLabel(m, summary.session) : fallbackTitle
  const content = read ? (
    <>
      {error ? <ActionError message={readFailureText(m, error)} onRetry={retry} /> : null}
      <KeyValueList items={sessionFacts(m, read.session)} />
      <Section title={m.nav_calibration()} level={3} id={`${ids}-calibration`} className="mt-4">
        <SessionCalibration session={read.session} admission={read.admission} label={label} tableLabel={label} />
      </Section>
      <Section title={m.newproject_notes()} level={3} id={`${ids}-notes`} className="mt-4">
        {summary?.session.notes ?? "–"}
      </Section>
    </>
  ) : error ? (
    <ActionError message={readFailureText(m, error)} onRetry={retry} />
  ) : (
    <DetailSkeleton label={m.common_loading()} />
  )
  const detail: PageDetail = {
    dockId: "sessions",
    title: label,
    status: read ? <ReadinessBadge readiness={admissionReadiness(read.admission)} unreviewed={read.admission.intake.unreviewedFrames} trashed={trashed} /> : undefined,
    actions,
    menu: menu.length > 0 ? { label: m.session_label(), items: menu } : undefined,
    content,
    onClose,
  }
  const close = () => setDialog(null)
  const dialogs = read ? (
    <>
      {dialog === "edit" ? <EditSessionDialog session={read.session} onClose={close} /> : null}
      <CorrectMetadataDialog session={read.session} open={dialog === "correct"} onOpenChange={(open) => !open && close()} />
      {dialog === "add" ? <AddToProjectDialog session={expectedSession(read.session)} target={confirmedTarget(read.session)} sessionName={label} open onOpenChange={(open) => !open && close()} /> : null}
    </>
  ) : null
  return { detail, dialogs }
}
