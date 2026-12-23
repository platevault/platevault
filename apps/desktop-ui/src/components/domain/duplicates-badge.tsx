/**
 * DuplicatesBadge (L2-domain, LIB-FR-22, J38 S11): a session row's verified
 * duplicate copies and their bytes, "{n} copies · {size}"; "–" when the
 * session has none. The badge opens the session's Duplicates review, which
 * moves nothing. Every session row carries it: Sessions, a Target's sessions
 * and a Project's sessions and suggestions. Project rows carry none.
 */
import type { SessionSummary } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { useFollowLink } from "@/components/app/links"
import { EMPTY, formatBytes } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

/** "{n} copies · {size}", or "–" when the session has no verified duplicate copies. */
export function duplicatesText(m: Messages, summary: Pick<SessionSummary, "duplicates">): string {
  const duplicates = summary.duplicates
  return duplicates && duplicates.copies > 0 ? m.sessions_duplicates_cell({ count: duplicates.copies, size: formatBytes(duplicates.bytes) }) : EMPTY
}

export function DuplicatesBadge({ summary }: { summary: Pick<SessionSummary, "duplicates"> & { session: { id: string } } }) {
  const m = useMessages()
  const follow = useFollowLink()
  const label = duplicatesText(m, summary)
  if (label === EMPTY) return label
  return <ActionButton size="xs" action={{ id: "duplicates-review", label, run: () => follow({ to: "/sessions/$sessionId/duplicates", params: { sessionId: summary.session.id } }) }} />
}
