/**
 * Move PlateVault's own leftover copy to the Trash (CAL-FR-07, CAL-AC-09;
 * astro_plan-07ym9). An adoption refused with `own_copy` names the adoption
 * operation that left an unregistered copy at the destination. The copy is
 * reviewed first (`calibration_review_own_copy_trash`: path, size, SHA-256),
 * and Confirm reads the review again and writes only when its digest is
 * unchanged. The library re-verifies the file before it moves it; a refused or
 * failed move leaves the copy in place and says so. The copy is never reused
 * or registered: the host runs the adoption's review again afterwards.
 *
 * shortcut: nothing in this UI starts an adoption yet (`calibration_adopt` has
 * no caller), so no refusal reaches this; mount it where the adoption refusal
 * is shown, passing the operation id the refusal names.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, type ErrorResponse, failureOf, library } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { formatBytes } from "@/lib/format"
import { pathText } from "@/lib/path-text"
import { readError } from "./parts"
import { homeWrite, invalidateLibraryReads } from "./queries"

/** The review moved since it was shown: reviewed again, nothing written. */
const CHANGED_ELSEWHERE: ErrorResponse = { code: "conflict", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] }

export function OwnCopyTrash({ operationId, onTrashed }: { operationId: string; onTrashed: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const review = useQuery({ ...libraryQuery("calibrationReviewOwnCopyTrash", operationId), retry: false })
  const [stayed, setStayed] = useState(false)
  const label = m.common_move_to_trash()
  const read = review.data
  const action: Action = !read
    ? {
        id: "trash-own-copy",
        label,
        run: async () => ({ ok: false, failure: { source: "library", command: "calibrationReviewOwnCopyTrash", error: CHANGED_ELSEWHERE } }),
        unavailable: { action: label, reason: review.error ? readError(m, review.error) : m.common_loading(), blockers: [] },
      }
    : {
        id: "trash-own-copy",
        label,
        confirm: { title: m.calibration_own_copy_trash_title(), summary: () => m.calibration_own_copy_trash_summary({ path: pathText(read.path), size: formatBytes(read.sizeBytes) }), confirm: { label, kind: "destructive" } },
        run: async (): Promise<ActionResult<unknown>> => {
          const fresh = await client.fetchQuery({ ...libraryQuery("calibrationReviewOwnCopyTrash", operationId), staleTime: 0 })
          if (fresh.digest !== read.digest) {
            await invalidateLibraryReads(client)
            return { ok: false, failure: { source: "library", command: "calibrationReviewOwnCopyTrash", error: CHANGED_ELSEWHERE } }
          }
          const result = await homeWrite(client, () => library.calibrationTrashOwnCopy(operationId, read.digest))
          // A refused or failed move is an answer, not a transport failure: the copy stayed, so the review stays too.
          if (result.ok) {
            setStayed(result.data.result.outcome !== "moved")
            if (result.data.result.outcome === "moved") onTrashed()
          }
          return result
        },
      }
  return (
    <>
      <ActionButton action={action} />
      {stayed ? <p role="status">{m.calibration_own_copy_trash_stayed()}</p> : null}
    </>
  )
}

/** Whether a failure is the adoption's `own_copy` refusal, and the operation it names. */
export function ownCopyOperation(error: unknown): string | null {
  const failure = failureOf(error)
  return failure?.source === "library" && failure.error.code === "own_copy" ? (failure.error.identity ?? null) : null
}
