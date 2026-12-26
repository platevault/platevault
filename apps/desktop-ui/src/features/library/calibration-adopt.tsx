/**
 * Calibration › Candidates › Add to calibration library (CAL-FR-06, CAL-FR-07,
 * CAL-AC-08; astro_plan-e7svb, astro_plan-t2yq3). A detected master is
 * reviewed first (`calibration_review_adoption` hashes the file and checks
 * the destination, and writes nothing), then Confirm adopts that review. An
 * adoption refused with `own_copy` shows PlateVault's own leftover copy with
 * its reviewed Move to Trash; once the copy has moved, the adoption is
 * reviewed and run again.
 *
 * A Project's generated master (an offer in its `Processing/`) opens the same
 * dialog from the Output step (`AdoptTarget`).
 *
 * shortcut: the destination is the master's own file name directly under
 * the chosen Calibration location; add a destination field when asked for.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { FileSearch } from "lucide-react"
import { useState } from "react"
import { type ActionResult, type AdoptionReview_Serialize, type CalibrationInputSummary_Serialize, type LibraryFailure, library, type LocationState, type ProcessingMasterOffer } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Column } from "@/components/app/contracts"
import { SelectField } from "@/components/app/fields"
import { EmptyState } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { conflictError, failureMessage, readFailureText } from "@/components/app/run-result"
import { ListPage } from "@/components/templates/list-page"
import type { PageViews } from "@/components/templates/parts"
import { calibrationKindText } from "@/components/domain/calibration-model"
import { pathName } from "@/lib/native-path"
import { nameText, pathText } from "@/lib/path-text"
import { OwnCopyTrash, ownCopyOperation } from "./calibration-own-copy"
import { kindLabel } from "./calibration-raw-sets"
import { allCandidatesQuery, homeWrite, locationsQuery } from "./queries"

export type Candidate = CalibrationInputSummary_Serialize

const candidateAssetId = (row: Candidate) => (row.input.form === "candidate" ? row.input.assetId : "")

function candidateName(row: Candidate): string {
  return (row.origin ? nameText(row.origin.relativePath) : "") || candidateAssetId(row)
}

/** What is adopted: a detected candidate, or a generated master a Project offered from its `Processing/` (CAL-FR-06). */
export type AdoptTarget = { candidate: Candidate; offer?: undefined } | { offer: ProcessingMasterOffer; candidate?: undefined }

const targetName = (target: AdoptTarget) => (target.offer ? nameText(target.offer.path) : candidateName(target.candidate))

export function AddToLibraryDialog({ target, onClose, onSettled }: { target: AdoptTarget; onClose: () => void; onSettled: (summary: string) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const locations = useQuery(locationsQuery())
  const calibration = (locations.data ?? []).filter((l: LocationState) => l.location.role === "calibration" && l.location.lifecycle === "active")
  const [chosen, setChosen] = useState("")
  const locationId = calibration.some((l) => l.location.id === chosen) ? chosen : (calibration[0]?.location.id ?? "")
  const [review, setReview] = useState<AdoptionReview_Serialize | null>(null)
  const [ownCopy, setOwnCopy] = useState<string | null>(null)
  const [retryError, setRetryError] = useState<string | null>(null)

  // The candidate is read again for its file's current revision and fingerprint, so the review names what is on disk now.
  const read = async (): Promise<ActionResult<AdoptionReview_Serialize>> => {
    if (target.offer) {
      // An offer is reviewed by its id and the digest it was offered with; the file name is kept under the chosen location.
      const name = pathName(target.offer.path)
      if (!name) return { ok: false, failure: { source: "library", command: "calibrationReviewAdoption", error: conflictError() } }
      return library.calibrationReviewAdoption({ offerId: target.offer.id, expectedSha256: target.offer.sha256 }, { locationId, relativePath: name })
    }
    const detail = await library.calibrationInput(target.candidate.input)
    if (!detail.ok) return detail
    const copy = detail.data.members.flatMap((member) => member.copies).find((c) => c.availability === "available")
    const name = copy ? pathName(copy.relativePath) : null
    if (!copy || !name) return { ok: false, failure: { source: "library", command: "calibrationInput", error: conflictError() } }
    return library.calibrationReviewAdoption(
      { assetId: copy.assetId, expected: { assetId: copy.assetId, decisionRevision: copy.decisionRevision, fingerprint: copy.fingerprint } },
      { locationId, relativePath: name },
    )
  }
  const adopt = async (reviewed: AdoptionReview_Serialize): Promise<ActionResult<unknown>> => {
    const result = await homeWrite(client, () => library.calibrationAdopt(reviewed.id, reviewed.revision))
    if (!result.ok) {
      setOwnCopy(ownCopyOperation(result.failure))
      return result
    }
    // A failed operation is an answer, not a transport failure: nothing was registered.
    if (result.data.state !== "completed") {
      const failure: LibraryFailure = { source: "library", command: "calibrationAdopt", error: result.data.error ?? conflictError() }
      setOwnCopy(ownCopyOperation(failure))
      return { ok: false, failure }
    }
    onSettled(m.store_saved_added_to_library({ name: targetName(target) }))
    onClose()
    return result
  }
  // CAL-AC-08: once the copy is in the Trash, the adoption is reviewed again and retried with every check run again.
  const retry = async () => {
    setOwnCopy(null)
    setRetryError(null)
    const fresh = await read()
    if (!fresh.ok) {
      setOwnCopy(ownCopyOperation(fresh.failure))
      return setRetryError(failureMessage(m, fresh.failure))
    }
    setReview(fresh.data)
    const again = await adopt(fresh.data)
    if (!again.ok) setRetryError(failureMessage(m, again.failure))
  }

  const reviewAction: Action = {
    id: "adopt-review",
    label: m.verb_review(),
    unavailable: locationId ? undefined : { action: m.verb_review(), reason: m.calibration_import_no_location(), blockers: [] },
    run: async () => {
      setOwnCopy(null)
      setRetryError(null)
      const result = await read()
      if (result.ok) setReview(result.data)
      // Review is where a drift-failed adoption finds PlateVault's own copy (CAL-AC-09), so its refusal mounts the Trash move too.
      else setOwnCopy(ownCopyOperation(result.failure))
      return result
    },
  }
  const label = m.project_output_adopt()
  const confirm: Action = {
    id: "adopt-confirm",
    label,
    unavailable: review ? undefined : { action: label, reason: m.calibration_adopt_review_first(), blockers: [] },
    run: () => adopt(review!),
  }
  return (
    <FormDialog title={m.project_output_adopt_title({ name: targetName(target) })} size="lg" open onOpenChange={(open) => !open && onClose()} confirm={confirm}>
      {calibration.length ? (
        <SelectField
          label={m.calibration_adopt_location()}
          value={locationId}
          options={calibration.map((l) => ({ value: l.location.id, label: l.location.name }))}
          onChange={(id) => {
            setChosen(id)
            setReview(null)
            setOwnCopy(null)
          }}
        />
      ) : locations.error ? (
        <p role="alert">{readFailureText(m, locations.error)}</p>
      ) : (
        <p>{m.calibration_import_no_location()}</p>
      )}
      <div>
        <ActionButton action={reviewAction} size="default" />
      </div>
      {review ? <p>{m.calibration_adopt_summary({ destination: pathText(review.destination.relativePath), sha256: review.source.sha256 })}</p> : null}
      {ownCopy ? (
        <>
          <p role="alert">{m.calibration_own_copy()}</p>
          <OwnCopyTrash operationId={ownCopy} onTrashed={() => void retry()} />
        </>
      ) : null}
      {retryError ? <p role="alert">{retryError}</p> : null}
    </FormDialog>
  )
}

/** Calibration › Candidates: the detected masters, each with Add to calibration library. */
export function CandidatesPage({ views }: { views: PageViews }) {
  const m = useMessages()
  const client = useQueryClient()
  const candidates = useQuery(allCandidatesQuery(client))
  const [adding, setAdding] = useState<Candidate | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [query, setQuery] = useState("")
  const rows = (candidates.data ?? []).filter((row) => row.input.form === "candidate" && candidateName(row).toLowerCase().includes(query.trim().toLowerCase()))
  const add = (row: Candidate): Action => ({ id: `add-${candidateAssetId(row)}`, label: m.project_output_adopt(), opensDialog: true, run: () => { setNotice(null); setAdding(row) } })
  const columns: Column<Candidate>[] = [
    { id: "candidate", header: m.calibration_master(), rowHeader: true, truncate: true, sortValue: candidateName, cell: candidateName },
    { id: "kind", header: m.calibration_column_kind(), sortValue: (r) => r.kind, cell: (r) => calibrationKindText(m, r.kind) },
    { id: "camera", header: m.calibration_key_camera(), sortValue: (r) => r.group.camera ?? "", cell: (r) => r.group.camera || "–" },
  ]
  return (
    <>
      {adding ? <AddToLibraryDialog target={{ candidate: adding }} onClose={() => setAdding(null)} onSettled={setNotice} /> : null}
      <ListPage
        title={m.nav_calibration()}
        summary={candidates.data ? m.calibration_candidates_count({ count: rows.length }) : undefined}
        notice={notice ? { tone: "info", title: notice } : null}
        views={views}
        table={{
          label: m.calibration_candidates(),
          rows,
          columns,
          columnsId: "calibration-candidates",
          getRowId: candidateAssetId,
          rowLabel: candidateName,
          primaryRowAction: add,
          loading: candidates.isPending,
          error: candidates.error ? { message: readFailureText(m, candidates.error), onRetry: () => void candidates.refetch() } : undefined,
          toolbar: { search: { label: m.calibration_search_candidates(), placeholder: m.calibration_search_candidates(), value: query, onChange: setQuery }, matchCount: rows.length },
          empty: <EmptyState icon={FileSearch} title={m.calibration_no_candidates()} action={null} />,
        }}
      />
    </>
  )
}
