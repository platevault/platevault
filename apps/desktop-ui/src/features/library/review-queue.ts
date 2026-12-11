/**
 * The Needs review queue (PIX-FR-18, J22 S1/S10): the library's light
 * sessions, in Sessions order, whose admission reads Needs review. The
 * library has no list of it, so each session's own `pix_session_intake`
 * decides; the rule stays the library's.
 */
import { useQuery } from "@tanstack/react-query"
import type { QueryClient } from "@tanstack/react-query"
import type { SessionSummary } from "@/api/ipc"
import { admissionQuery, SESSION_PAGE, sessionsPageQuery } from "./queries"
import { admissionReadiness } from "./words"

/** Ids in the queue, from the sessions listed and the readiness each one reads; unread ones are not in it. */
export function queueIds(sessions: readonly SessionSummary[], readiness: readonly (string | undefined)[]): string[] {
  return sessions.flatMap((s, i) => (readiness[i] === "needs_review" ? [s.session.id] : []))
}

/** How many admission reads run at once: the queue reads every session, so it does not open them all together. */
const READ_AT_ONCE = 16

/** Every light session in Sessions order: pages of `SESSION_PAGE` until one comes back short. */
async function readAllSessions(client: QueryClient): Promise<SessionSummary[]> {
  const all: SessionSummary[] = []
  for (;;) {
    const page = await client.fetchQuery({ ...sessionsPageQuery(null, all.length), staleTime: 0 })
    all.push(...page)
    if (page.length < SESSION_PAGE) return all
  }
}

/** The whole queue and the sessions it was read from. A session that cannot be read rejects the read: it is never left out. */
async function readQueue(client: QueryClient): Promise<{ sessions: SessionSummary[]; ids: string[] }> {
  const sessions = await readAllSessions(client)
  const readiness: string[] = []
  for (let i = 0; i < sessions.length; i += READ_AT_ONCE) {
    const chunk = sessions.slice(i, i + READ_AT_ONCE)
    readiness.push(...(await Promise.all(chunk.map(async (s) => admissionReadiness(await client.fetchQuery({ ...admissionQuery(s.session.id), staleTime: 0 }))))))
  }
  return { sessions, ids: queueIds(sessions, readiness) }
}

/** The queue as the page reads it: `pending` while it is read, `error` (with `refetch`) when a read failed. Its key sits under `libraryListSessions`, so a library write refreshes it. */
export function useReviewQueue(client: QueryClient, enabled: boolean) {
  const query = useQuery({ queryKey: ["library", "libraryListSessions", "review-queue"], queryFn: () => readQueue(client), enabled })
  return { ids: query.data?.ids ?? [], sessions: query.data?.sessions ?? [], pending: query.isPending, error: query.error, refetch: () => void query.refetch() }
}

/** The queue read now, for a step that moves on from it (Import, Finish review). Rejects when any read fails. */
export async function readReviewQueue(client: QueryClient): Promise<string[]> {
  return (await readQueue(client)).ids
}

/** The next session after `finished` in the queue, else null: an empty queue goes back to the list. */
export function nextInQueue(ids: readonly string[], finished: string): string | null {
  return ids.find((id) => id !== finished) ?? null
}
