/**
 * `View (previous)/` as a panel (066 VSEL-FR-14, STO-FR-10): what an earlier
 * Apply left behind, each file with keep, move and Trash. The View tab reads
 * the list itself and shows loading and failure apart from an empty folder;
 * the Apply sheet lists the unreviewed files with the same actions.
 */
import { type QueryClient, useQuery, useQueryClient } from "@tanstack/react-query"
import { CopyCheck, FolderOpen, Trash2 } from "lucide-react"
import { type ActionResult, failureOf, library, type PreviousItem_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Column, MenuItem } from "@/components/app/contracts"
import { BoxTable } from "@/components/app/box"
import { ActionError, TableSkeleton } from "@/components/app/feedback"
import { readFailureMessage } from "@/components/app/run-result"
import type { Messages } from "@/lib/i18n"
import { previousItemsQuery, projectWrite } from "./queries"
import { pathText } from "./words"
import { pathKey } from "@/lib/native-path"

export function previousReason(m: Messages, item: PreviousItem_Serialize): string {
  if (item.review === "kept") return m.project_previous_kept()
  switch (item.reason) {
    case "changed_copy":
      return m.project_previous_changed()
    case "unverified_copy":
      return m.project_previous_unverified()
    case "unticked_file":
      return m.project_previous_unplaced()
    case "unverified_link":
      return m.view_previous_unverified_link()
  }
}

/** Keep, move or Trash one file; `after` runs once a choice has been recorded (the sheet reads its plan again there). */
export function previousActions(m: Messages, client: QueryClient, projectId: string, item: PreviousItem_Serialize, after?: () => Promise<void>): MenuItem[] {
  const review = (resolution: "kept" | "moved" | "trashed") => async (): Promise<ActionResult<unknown>> => {
    const result = await projectWrite(client, () => library.projectReviewPreviousItem(projectId, item.path, resolution))
    if (result.ok) await after?.()
    return result
  }
  const name = pathText(item.path)
  return [
    ...(item.review === "kept" ? [] : [{ id: "keep", label: m.status_keep(), icon: CopyCheck, run: review("kept") }]),
    { id: "move", label: m.project_previous_move(), icon: FolderOpen, run: review("moved") },
    {
      id: "trash",
      label: m.common_move_to_trash(),
      icon: Trash2,
      kind: "destructive",
      confirm: { title: m.common_trash_named_title({ name }), groups: [{ label: m.project_previous_title(), rows: [{ file: name, from: name, action: "trash", size: 0, sha256: item.evidence.sha256 ?? undefined }], defaultOpen: true }], confirm: { label: m.common_move_to_trash(), kind: "destructive" } },
      run: review("trashed"),
    },
  ]
}

export function PreviousTable({ projectId, items, actions = true, after }: { projectId: string; items: readonly PreviousItem_Serialize[]; actions?: boolean; after?: () => Promise<void> }) {
  const m = useMessages()
  const client = useQueryClient()
  const columns: Column<PreviousItem_Serialize>[] = [
    { id: "file", header: m.dialog_col_file(), cell: (r) => pathText(r.path), sortValue: (r) => pathText(r.path), rowHeader: true, truncate: true },
    { id: "reason", header: m.dialog_col_status(), cell: (r) => previousReason(m, r), sortValue: (r) => previousReason(m, r), truncate: true },
  ]
  return (
    <BoxTable
      label={m.project_previous_title()}
      rows={[...items]}
      columns={columns}
      getRowId={(r) => pathKey(r.path)}
      rowLabel={(r) => pathText(r.path)}
      rowActions={(r) => (actions ? previousActions(m, client, projectId, r, after) : [])}
      empty={m.view_previous_empty()}
    />
  )
}

/**
 * The View tab's list. An unread list is loading or failed with Retry, never
 * the empty folder; a failed re-read shows the failure with Retry and not the last list, which would read as current.
 */
export function PreviousPanel({ projectId, locked }: { projectId: string; locked: boolean }) {
  const m = useMessages()
  const previous = useQuery(previousItemsQuery(projectId))
  const failure = previous.error ? failureOf(previous.error) : null
  const error = previous.error ? <ActionError className="p-3" message={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} onRetry={() => void previous.refetch()} /> : null
  if (error || !previous.data) return error ?? <TableSkeleton rows={2} columns={2} label={m.common_loading()} />
  return <PreviousTable projectId={projectId} items={previous.data} actions={!locked} />
}
