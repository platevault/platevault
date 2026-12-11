/**
 * The Needs review queue (PIX-FR-18, J22 S1/S10): the library's light
 * sessions, in Sessions order, whose admission reads Needs review. The
 * library has no list of it, so each session's own `pix_session_intake`
 * decides; the rule stays the library's.
 */
import { useQueries } from "@tanstack/react-query"
import type { QueryClient } from "@tanstack/react-query"
import type { SessionSummary } from "@/api/ipc"
import { admissionQuery, sessionsQuery } from "./queries"
import { admissionReadiness } from "./words"

/** Ids in the queue, from the sessions listed and the readiness each one reads; unread ones are not in it. */
export function queueIds(sessions: readonly SessionSummary[], readiness: readonly (string | undefined)[]): string[] {
  return sessions.flatMap((s, i) => (readiness[i] === "needs_review" ? [s.session.id] : []))
}

/** The queue as the page reads it: `pending` while any session's readiness is still being read. */
export function useReviewQueue(sessions: readonly SessionSummary[] | undefined): { ids: string[]; pending: boolean } {
  const list = sessions ?? []
  const reads = useQueries({
    queries: list.map((s) => ({ ...admissionQuery(s.session.id), enabled: sessions !== undefined })),
    combine: (results) => results.map((r) => (r.data ? admissionReadiness(r.data) : undefined)),
  })
  return { ids: queueIds(list, reads), pending: sessions === undefined || reads.some((r) => r === undefined) }
}

/** The queue read now, for a step that moves on from it (Import, Finish review). */
export async function readReviewQueue(client: QueryClient): Promise<string[]> {
  const sessions = await client.fetchQuery({ ...sessionsQuery(null), staleTime: 0 })
  const readiness = await Promise.all(
    sessions.map(async (s) => {
      try {
        return admissionReadiness(await client.fetchQuery({ ...admissionQuery(s.session.id), staleTime: 0 }))
      } catch {
        return undefined
      }
    }),
  )
  return queueIds(sessions, readiness)
}

/** The next session after `finished` in the queue, else null: an empty queue goes back to the list. */
export function nextInQueue(ids: readonly string[], finished: string): string | null {
  return ids.find((id) => id !== finished) ?? null
}
