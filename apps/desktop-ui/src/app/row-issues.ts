/**
 * The issues a row owns (F7, P-ISS1), from `library_issues`: a Project or
 * Session row offers Dismiss for each dismissable issue and Restore
 * for each dismissed one, through the library's fingerprints. A Project's
 * own waiting work (View (previous) to review) can't be dismissed.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { type ActionResult, type Issue as LibraryIssue, library } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { issuePageLink } from "@/app/status-bar"
import { toast } from "@/components/app/feedback"
import type { Issue, IssueKind, IssueOwner } from "@/components/app/issue-copy"
import { failureMessage } from "@/components/app/run-result"
import { type IssueCallbacks, type IssueView, NO_ISSUES, type OwnIssues, rowIssues } from "@/components/app/issue-actions"

function clientIssue(issue: LibraryIssue): Issue {
  return { id: issue.id, kind: issue.kind, severity: issue.severity, count: issue.count, bytes: issue.bytes ?? undefined, name: issue.name, owner: issue.owner, to: issuePageLink(issue.page).to, dismissable: issue.dismissable }
}

export interface RowIssues {
  /** One row's issues, counting and dismissed. */
  of: (owner: IssueOwner) => OwnIssues
  /**
   * A session row's issues: those it owns, plus each library-wide count (Needs a Target, Not in any
   * Project, Needs calibration) it is a member of. The row shares the count's fingerprint, so Dismiss
   * and Restore act on the library's issue; the count itself stays in the status bar once.
   */
  ofSession: (id: string, member: readonly IssueKind[]) => OwnIssues
  callbacks: IssueCallbacks
  /**
   * Dismisses or restores `issues` in one go (the row keys, 063 FR-042a) and answers the fingerprints it changed, so one Undo can
   * put exactly those back. A refusal stops the batch with a toast; what was written before it stays and is answered.
   */
  change: (mode: "dismiss" | "restore", issues: readonly Issue[]) => Promise<string[]>
  /** `change` for fingerprints already known: the Undo of a batch. */
  changePrints: (mode: "dismiss" | "restore", prints: readonly string[]) => Promise<string[]>
}

/** The library's issues for any row owner (a Project, a session). */
export function useRowIssues(): RowIssues {
  const m = useMessages()
  const client = useQueryClient()
  const read = useQuery(libraryQuery("libraryIssues"))
  const data = read.data
  const view: IssueView | null = data ? { issues: data.issues.map(clientIssue), dismissed: data.dismissed.map(clientIssue) } : null
  const fingerprint = (issue: Issue) => [...(data?.issues ?? []), ...(data?.dismissed ?? [])].find((i) => i.id === issue.id)?.fingerprint
  // The menu item can't hold a refusal, so a failed dismissal says why in a toast; the issue stays as it was.
  const settle = async (pending: Promise<ActionResult<null>>) => {
    const result = await pending
    if (result.ok) await Promise.all([client.invalidateQueries({ queryKey: libraryKey("libraryIssues") }), client.invalidateQueries({ queryKey: libraryKey("librarySessionsBrowse") })])
    else toast({ message: failureMessage(m, result.failure) })
  }
  const changePrints = async (mode: "dismiss" | "restore", prints: readonly string[]) => {
    const done: string[] = []
    for (const print of prints) {
      const result = await (mode === "dismiss" ? library.libraryDismissIssue(print) : library.libraryRestoreIssue(print))
      if (!result.ok) {
        toast({ message: failureMessage(m, result.failure) })
        break
      }
      done.push(print)
    }
    await Promise.all([client.invalidateQueries({ queryKey: libraryKey("libraryIssues") }), client.invalidateQueries({ queryKey: libraryKey("librarySessionsBrowse") })])
    return done
  }
  return {
    changePrints,
    change: (mode, list) => changePrints(mode, [...new Set(list.flatMap((issue) => fingerprint(issue) ?? []))]),
    of: (owner) => (view ? rowIssues(view, owner) : NO_ISSUES),
    ofSession: (id, member) => {
      if (!view) return NO_ISSUES
      const own = rowIssues(view, { kind: "session", id })
      const counted = (list: readonly Issue[]) => list.filter((i) => i.owner.kind === "library" && member.includes(i.kind)).map((i): Issue => ({ ...i, count: 1, owner: { kind: "session", id } }))
      return { live: [...own.live, ...counted(view.issues)], dismissed: [...own.dismissed, ...counted(view.dismissed)] }
    },
    callbacks: {
      onDismiss: (issue) => {
        const print = fingerprint(issue)
        if (print) void settle(library.libraryDismissIssue(print))
      },
      onRestore: (issue) => {
        const print = fingerprint(issue)
        if (print) void settle(library.libraryRestoreIssue(print))
      },
    },
  }
}
