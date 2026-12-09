/**
 * Sessions › Archive… (STO-FR-06, STO-FR-13, LIB-FR-17, J28): the same core
 * review Wrap up uses, for one session of the Sessions list. The destination
 * is any Active Captures location the library lists, the Default preselected
 * and named; the review (`sessions_archive_review`) says what moves and what
 * stays, and Archive sends the review's digest (`sessions_archive`), which the
 * library refuses when the review moved since.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { library, type SessionSummary } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Notice } from "@/components/app/feedback"
import { SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { sessionLabel } from "@/components/domain/session-label"
import { formatBytes, formatCount } from "@/lib/format"
import { homeWrite } from "./queries"
import { reasonText } from "./words"

export function ArchiveSessionDialog({ session, open, onOpenChange }: { session: SessionSummary; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const locations = useQuery({ ...libraryQuery("archiveDestinations"), enabled: open })
  const destinations = locations.data ?? []
  const [picked, setPicked] = useState("")
  // Until the user picks one, the Default is preselected (J28 S1a).
  const chosen = destinations.some((d) => d.location.id === picked) ? picked : (destinations.find((d) => d.isDefault)?.location.id ?? "")
  const id = session.session.id
  const read = useQuery({ ...libraryQuery("sessionsArchiveReview", [id], chosen), enabled: open && chosen !== "" })
  const review = chosen === "" ? undefined : read.data
  const offer = review?.sessions.find((s) => s.sessionId === id)
  const moves = offer && offer.keptBy.length === 0 && offer.hold === null ? offer.files : []
  const label = m.wrapup_archive_title()
  const blocked = (reason: string): Action["unavailable"] => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  const unavailable: Action["unavailable"] = !locations.data
    ? blocked(m.common_loading())
    : destinations.length === 0
      ? blocked(m.wrapup_no_archive_location())
      : !review
        ? blocked(read.isError ? m.home_read_failed() : m.common_loading())
        : moves.length === 0
          ? blocked(m.wrapup_nothing_to_archive())
          : undefined
  const status = !offer ? "–" : offer.keptBy.length > 0 ? m.wrapup_stays_used_by({ names: offer.keptBy.join(", ") }) : offer.hold ? reasonText(m, offer.hold.code) : m.wrapup_moves()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.op_archive_title({ name: sessionLabel(m, session.session) })}
      confirm={{
        id: "archive-session",
        label,
        kind: "primary",
        unavailable,
        run: () => (review && moves.length > 0 ? homeWrite(client, () => library.sessionsArchive({ destination: review.destination, sessions: [id], digest: review.digest })) : undefined),
      }}
    >
      <SelectField
        label={m.wrapup_destination()}
        value={chosen}
        options={[{ value: "", label: destinations.length === 0 ? m.wrapup_no_archive_location() : m.wrapup_choose_destination() }, ...destinations.map((d) => ({ value: d.location.id, label: d.isDefault ? m.wrapup_destination_default({ name: d.location.name }) : d.location.name }))]}
        onChange={setPicked}
        disabled={destinations.length === 0}
      />
      {locations.data && destinations.length === 0 ? <Notice tone="warning" title={m.wrapup_no_archive_location()} /> : null}
      {review ? (
        <KeyValueList
          items={[
            { label: m.dialog_col_status(), value: status },
            { label: m.wrapup_col_detail(), value: m.wrapup_items({ count: offer?.files.length ?? 0 }) },
            { label: m.dialog_col_size(), value: formatBytes((offer?.files ?? []).reduce((t, f) => t + f.sizeBytes, 0)) },
            ...(review.links.length > 0 ? [{ label: m.wrapup_link_updates(), value: formatCount(review.links.length) }] : []),
          ]}
        />
      ) : null}
    </FormDialog>
  )
}
