/**
 * Acting on a search or Browse result (PLAN-TGT-FR-03, D-W152, D-W164).
 * `targets_search_result_action` opens a Target already in My targets
 * unchanged and adds any other result to My targets as a favourite. Result
 * rows carry no Add button: the row's click is the action. The search stays
 * open after an add, and a failed add stays visible with Retry until the
 * next attempt or a new search. While one result's action runs, its row
 * shows a spinner and every other click is ignored.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useEffect, useRef, useState } from "react"
import { type LibraryFailure, library, type TargetsSearchResult } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { toast } from "@/components/app/feedback"
import { targetsWrite } from "./queries"

export interface ResultAction {
  /** Open or add `result`. */
  act: (result: TargetsSearchResult) => Promise<void>
  /** The result being acted on. */
  pending: string | null
  /** The last add that failed, with the library's reason. */
  failed: { result: TargetsSearchResult; failure: LibraryFailure } | null
  dismiss: () => void
}

/** `query` is the search text: a new search drops the last failure, which named an earlier result. */
export function useResultAction(open: (targetId: string) => void, query: string): ResultAction {
  const m = useMessages()
  const client = useQueryClient()
  const [pending, setPending] = useState<string | null>(null)
  const [failure, setFailure] = useState<{ result: TargetsSearchResult; failure: LibraryFailure; search: number } | null>(null)
  // A ref as well as the state, so a second click before the re-render is ignored too.
  const running = useRef(false)
  // One id per search, bumped on every query change (adjusted while rendering, so no render sees the old id
  // with the new query). Text is never compared: returning to an earlier query is a new search.
  const [search, setSearch] = useState({ query, id: 0 })
  let current = search.id
  if (search.query !== query) {
    current = search.id + 1
    setSearch({ query, id: current })
  }
  // The newest id, for an action that finishes after it changed.
  const latest = useRef(current)
  useEffect(() => {
    latest.current = current
    setFailure(null)
  }, [current])
  // Derived while rendering: a failure from an older search is never committed, not even for one frame.
  const failed = failure && failure.search === current ? { result: failure.result, failure: failure.failure } : null
  async function act(result: TargetsSearchResult) {
    if (running.current) return
    running.current = true
    const started = current
    setPending(result.target.id)
    setFailure(null)
    const outcome = await targetsWrite(client, () => library.targetsSearchResultAction(result))
    running.current = false
    setPending(null)
    if (!outcome.ok) {
      if (started !== latest.current) return
      setFailure({ result, failure: outcome.failure, search: started })
      return
    }
    if (outcome.data.action === "open") open(outcome.data.target.candidate.id)
    else toast({ message: m.store_saved_added_to_my_targets({ name: outcome.data.target.candidate.designation }) })
  }
  return { act, pending, failed, dismiss: () => setFailure(null) }
}
