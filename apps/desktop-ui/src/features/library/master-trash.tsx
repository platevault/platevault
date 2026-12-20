/**
 * Move to Trash for a whole library master (068 CAL-FR-17, CAL-AC-20). The
 * review is the library's own read: each version file with its identity and
 * SHA-256 and the sessions pinned on any version. A Project using any version
 * refuses it, naming the Projects, so the action stays off and says why.
 *
 * Confirm reads the review again and writes only the digest the user saw: a
 * review that moved since is refused and shown again, never written. The
 * library re-verifies each file before its move and keeps the master, with the
 * pins to files that stayed, when a file did not move.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ActionResult, type ErrorResponse, failureOf, library, type MasterTrashReview } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import type { Action, FileRow } from "@/components/app/contracts"
import { toast } from "@/components/app/feedback"
import { formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { nameText, pathText } from "@/lib/path-text"
import { readError } from "./parts"
import { homeWrite, invalidateLibraryReads } from "./queries"
import { reasonText } from "./words"

const CHANGED_ELSEWHERE: ErrorResponse = { code: "conflict", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] }
const changed = (): ActionResult<never> => ({ ok: false, failure: { source: "library", command: "calibrationTrashMasterReview", error: CHANGED_ELSEWHERE } })

export interface MasterTrashOptions {
  /** The open master's id, or undefined while none is open: nothing is read. */
  masterId: string | undefined
  name: string
  /** Session labels by id, to name the sessions that need calibration again. */
  sessions: ReadonlyMap<string, string>
  /** A refusal or a partial result, as words for the page's notice; null clears it. */
  onNotice: (notice: string | null) => void
  /** The master is gone: every file moved. */
  onGone: () => void
}

/** The Projects a refusal names, or null when the failure is no master refusal. */
function refusedBy(error: unknown): string | null {
  const failure = failureOf(error)
  const refusal = failure?.source === "library" ? failure.error.masterRefusal : null
  return refusal ? refusal.projects.join(", ") : null
}

function fileRows(m: Messages, review: MasterTrashReview): FileRow[] {
  return review.files.map((f) => ({ file: nameText(f.path), from: pathText(f.path), action: "trash", size: f.sizeBytes, sha256: f.sha256, status: f.support.support === "unsupported" ? { label: m.calibration_trash_master_unsupported() } : undefined }))
}

/** The Move to Trash action of the open master, or null while none is open. */
export function useMasterTrash({ masterId, name, sessions, onNotice, onGone }: MasterTrashOptions): Action | null {
  const m = useMessages()
  const client = useQueryClient()
  const review = useQuery({ ...libraryQuery("calibrationTrashMasterReview", masterId ?? ""), enabled: masterId !== undefined, retry: false })
  if (masterId === undefined) return null
  const label = m.common_move_to_trash()
  const off = (reason: string, blockers: { label: string }[] = []): Action => ({ id: "trash-master", label, run: async () => changed(), unavailable: { action: label, reason, blockers } })
  if (review.error) {
    const projects = refusedBy(review.error)
    return off(projects !== null ? m.calibration_trash_master_refused({ projects }) : readError(m, review.error))
  }
  const read = review.data
  if (!read) return off(m.common_loading())
  const held = read.files.filter((f) => f.support.support === "unsupported")
  if (held.length) return off(m.calibration_trash_master_unsupported(), held.map((f) => ({ label: nameText(f.path) })))
  const sessionNames = read.sessions.map((id) => sessions.get(id) ?? id)
  return {
    id: "trash-master",
    label,
    confirm: {
      title: m.common_trash_named_title({ name }),
      summary: () => [m.calibration_trash_master_files({ count: read.files.length }), ...(sessionNames.length ? [m.calibration_trash_master_sessions({ sessions: sessionNames.join(", ") })] : [])].join(". "),
      groups: [{ label: name, rows: fileRows(m, read), defaultOpen: true }],
      confirm: { label, kind: "destructive" },
    },
    run: async (): Promise<ActionResult<unknown>> => {
      // Read again now: a review that moved since the dialog opened is shown again, never written.
      const fresh = await client.fetchQuery({ ...libraryQuery("calibrationTrashMasterReview", masterId), staleTime: 0 }).then(
        (data) => ({ ok: true as const, data }),
        (error: unknown) => ({ ok: false as const, error }),
      )
      if (!fresh.ok || fresh.data.digest !== read.digest) {
        await invalidateLibraryReads(client)
        if (!fresh.ok) onNotice(refusedBy(fresh.error) !== null ? m.calibration_trash_master_refused({ projects: refusedBy(fresh.error) ?? "" }) : null)
        return changed()
      }
      const result = await homeWrite(client, () => library.calibrationTrashMaster(masterId, read.digest))
      if (!result.ok) {
        const projects = result.failure.source === "library" ? (result.failure.error.masterRefusal?.projects.join(", ") ?? null) : null
        // A refusal means the review is out of date (a Project began using the master): read it again. Any other failure keeps the dialog and its Retry, which a re-read would unmount.
        if (projects !== null) await invalidateLibraryReads(client)
        onNotice(projects !== null ? m.calibration_trash_master_refused({ projects }) : null)
        return result
      }
      const left = result.data.remaining
      if (left.length) {
        onNotice(m.calibration_trash_master_partial({ moved: formatCount(result.data.moved.length), left: formatCount(left.length), reasons: [...new Set(left.map((r) => reasonText(m, r.reason.code)))].join("; ") }))
        return result
      }
      onNotice(null)
      toast({ message: m.calibration_trash_master_done({ name }) })
      onGone()
      return result
    },
  }
}
