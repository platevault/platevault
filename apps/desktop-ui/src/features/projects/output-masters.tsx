/**
 * Generated calibration masters found in the Project's `Processing/` (070
 * RES-FR-11, CAL-FR-06, CAL-FR-15), listed apart from Results: they are
 * offers, never Results. Hide declines an offer and Offer again restores it,
 * each against the digest shown. Add to calibration library opens the reviewed
 * adoption dialog of Calibration (CAL-FR-06), with its own-copy refusal and
 * retry; an adopted offer shows as adopted.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { failureOf, library, type ProcessingMasterOffer, type ProcessingMasterListing, type ProjectSummary } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useAdoptOfferDialog } from "@/app/adopt-offer"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Column } from "@/components/app/contracts"
import { ActionError, TableSkeleton } from "@/components/app/feedback"
import { failureMessage } from "@/components/app/run-result"
import { MasterAgeBadge } from "@/components/domain/master-age-badge"
import { isLocked } from "./queries"
import { kindText, pathText } from "./words"

/** The section's content: a failed read is an error with Retry, never an empty list. */
export function OutputMasters({ projectId, lifecycle }: { projectId: string; lifecycle: ProjectSummary["lifecycle"] }) {
  const locked = isLocked(lifecycle)
  const m = useMessages()
  const client = useQueryClient()
  const AdoptDialog = useAdoptOfferDialog()
  const [adding, setAdding] = useState<ProcessingMasterOffer | null>(null)
  const masters = useQuery({ ...libraryQuery("projectProcessingMastersList", projectId), refetchInterval: locked ? false : 1000 })
  if (masters.error) {
    const failure = failureOf(masters.error)
    return <ActionError message={failure ? failureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void masters.refetch()} />
  }
  if (!masters.data) return <TableSkeleton rows={2} columns={5} label={m.common_loading()} />
  const refresh = () => client.invalidateQueries({ queryKey: libraryKey("projectProcessingMastersList", projectId) })
  const change = (row: ProcessingMasterListing) => {
    const hide = !row.hidden
    return async () => {
      const { offer } = row
      const result = await (hide ? library.projectDismissProcessingMaster : library.projectRestoreProcessingMaster)(offer.id, offer.sha256)
      await refresh()
      return result
    }
  }
  const columns: Column<ProcessingMasterListing>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => pathText(r.offer.path), sortValue: (r) => pathText(r.offer.path), rowHeader: true, truncate: true },
    { id: "kind", header: m.project_col_kind(), cell: (r) => kindText(m, r.offer.classification.kind), sortValue: (r) => r.offer.classification.kind },
    { id: "captured", header: m.coverage_captured(), cell: (r) => r.offer.capturedOn ?? "–", sortValue: (r) => r.offer.capturedOn ?? "" },
    { id: "age", header: m.domain_criterion_age(), cell: (r) => (r.old && r.ageDays !== null ? <MasterAgeBadge ageDays={r.ageDays} /> : r.ageDays === null ? "–" : String(r.ageDays)), sortValue: (r) => r.ageDays ?? -1, align: "right" },
    { id: "state", header: m.dialog_col_status(), cell: (r) => (r.offer.state === "adopted" ? m.status_adopted() : r.hidden ? m.calibration_hidden() : m.status_offered()), sortValue: (r) => (r.hidden ? 1 : 0) },
    {
      id: "action",
      header: "",
      sortValue: (r) => (r.hidden ? 1 : 0),
      cell: (r) => {
        if (r.offer.state === "adopted") return null
        const label = r.hidden ? m.project_output_offer_again() : m.project_output_hide_offer()
        // A Closed or Archived Project's offers stay as they were (RES-AC-29): name the reason, write nothing.
        const unavailable = locked ? { action: m.actions_blocked({ action: label }), reason: lifecycle === "closed" ? m.project_closed() : m.status_archived(), blockers: [] } : undefined
        const addLabel = m.project_output_adopt()
        const addUnavailable = locked ? { ...unavailable!, action: m.actions_blocked({ action: addLabel }) } : undefined
        return (
          <>
            <ActionButton size="xs" action={{ id: "add-master", label: addLabel, opensDialog: true, unavailable: addUnavailable, run: () => setAdding(r.offer) }} />
            <ActionButton size="xs" action={{ id: `${r.hidden ? "restore" : "hide"}-master`, label, unavailable, run: change(r) }} />
          </>
        )
      },
    },
  ]
  return (
    <>
      {adding && AdoptDialog ? <AdoptDialog offer={adding} onClose={() => setAdding(null)} onSettled={() => void refresh()} /> : null}
      <BoxTable label={m.project_output_masters()} rows={masters.data} columns={columns} getRowId={(r) => r.offer.id} empty={m.project_output_masters_empty()} rowLabel={(r) => pathText(r.offer.path)} />
    </>
  )
}
