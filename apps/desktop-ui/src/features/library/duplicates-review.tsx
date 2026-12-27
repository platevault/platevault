/**
 * Duplicates review (`/sessions/$sessionId/duplicates`; LIB-FR-22, J38 S11,
 * J39 S2): one session's verified duplicate copies, opened from its
 * duplicates badge. A group per SHA-256 the session's live frames share with
 * another live copy in a registered location, each listing every copy and
 * where it lives (`library_session_duplicates`).
 *
 * Read-only: the review names no kept copy and offers no removal. Wrap up's
 * Move to Trash names the kept copy (J39 S3, STO-FR-16), and the library
 * clean-up (Sessions › Clean up library…) removes duplicate copies.
 */
import { useParams } from "@tanstack/react-router"
import { useQuery } from "@tanstack/react-query"
import { Copy } from "lucide-react"
import { type DuplicateCandidate, type DuplicateCopy, failureOf } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { BoxTable } from "@/components/app/box"
import type { Column } from "@/components/app/contracts"
import { ActionError, DetailSkeleton, EmptyState } from "@/components/app/feedback"
import { sessionLabel } from "@/components/domain/session-label"
import { DetailPage, type DetailSection } from "@/components/templates/detail-page"
import { formatBytes } from "@/lib/format"
import { nameText, pathText } from "@/lib/path-text"
import { readFailureText } from "@/components/app/run-result"
import { locationsQuery, sessionDuplicatesQuery, sessionQuery } from "./queries"

export function DuplicatesReviewPage() {
  const m = useMessages()
  const { sessionId = "" } = useParams({ strict: false }) as { sessionId?: string }
  const session = useQuery(sessionQuery(sessionId))
  const groups = useQuery(sessionDuplicatesQuery(sessionId))
  const locations = useQuery(locationsQuery())
  const retry = () => void Promise.all([session.refetch(), groups.refetch(), locations.refetch()])
  if (!session.data || !groups.data) {
    const failure = failureOf(session.error ?? groups.error)
    if (failure?.source === "library" && failure.error.code === "not_found") return <EmptyState icon={Copy} title={m.session_missing_title()} titleAs="h1" action={null} />
    const error = session.error ?? groups.error
    if (error) return <EmptyState icon={Copy} title={readFailureText(m, error)} titleAs="h1" action={<ActionButton action={{ id: "retry", label: m.verb_retry(), run: retry }} />} />
    return <DetailSkeleton label={m.common_loading()} />
  }
  const summary = session.data.detail.summary
  const own = new Set(summary.session.assetIds)
  const names = new Map((locations.data ?? []).map(({ location }) => [location.id, location.name]))
  const error = session.error ?? groups.error ?? locations.error
  const columns: Column<DuplicateCopy>[] = [
    { id: "location", header: m.duplicates_column_location(), rowHeader: true, sortValue: (c) => names.get(c.locationId) ?? null, cell: (c) => names.get(c.locationId) ?? "–" },
    { id: "path", header: m.duplicates_column_path(), truncate: true, sortValue: (c) => pathText(c.relativePath), cell: (c) => pathText(c.relativePath) },
    { id: "size", header: m.duplicates_column_size(), align: "right", sortValue: (c) => c.sizeBytes, cell: (c) => formatBytes(c.sizeBytes) },
  ]
  const table = (group: DuplicateCandidate) => <BoxTable label={groupName(group, own)} rows={group.copies} columns={columns} getRowId={(c) => c.assetId} empty={m.storage_no_duplicates()} />
  const sections: DetailSection[] =
    groups.data.length > 0
      ? groups.data.map((group) => ({ id: `group-${group.sha256}`, title: groupName(group, own), count: group.copies.length, flush: true, content: table(group) }))
      : [{ id: "groups", title: m.storage_duplicates(), count: 0, flush: true, content: table({ sha256: "", sizeBytes: 0, copies: [] }) }]
  return (
    <DetailPage
      path={[
        { label: m.nav_sessions(), link: { to: "/sessions" } },
        { label: sessionLabel(m, summary.session), link: { to: "/sessions/$sessionId", params: { sessionId: summary.session.id } } },
      ]}
      title={m.duplicates_review_page()}
      statusFeedback={error ? <ActionError message={readFailureText(m, error)} onRetry={retry} /> : null}
      sections={sections}
    />
  )
}

/** A group reads as the session's own copy's file name ("M-1.fits"), or the first copy's. */
function groupName(group: DuplicateCandidate, own: Set<string>): string {
  const copy = group.copies.find((c) => own.has(c.assetId)) ?? group.copies[0]
  return copy ? nameText(copy.relativePath) : ""
}
