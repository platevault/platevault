/**
 * The issues Projects own (F7, P-ISS1): a Project row and the Project page offer
 * Dismiss for each dismissable issue and Restore for each dismissed one. A
 * Project's own waiting work (View (previous) to review) can't be dismissed.
 */
import { useRowIssues } from "@/app/row-issues"
import type { IssueCallbacks, OwnIssues } from "@/components/app/issue-actions"

export interface ProjectIssues {
  /** One Project's issues, counting and dismissed. */
  of: (projectId: string) => OwnIssues
  callbacks: IssueCallbacks
}

export function useProjectIssues(): ProjectIssues {
  const { of, callbacks } = useRowIssues()
  return { of: (projectId) => of({ kind: "project", id: projectId }), callbacks }
}
