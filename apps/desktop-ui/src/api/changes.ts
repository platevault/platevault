/**
 * One refresh for every change to the library, wherever the page that shows it.
 *
 * A change reaches the webview two ways: a `library.*` write made from this
 * webview (a page, the dev MCP bridge, a test driver), and an event the host
 * emits for a change it made itself (a settled scan, new captures, a saved
 * Activity row). Either invalidates every `libraryKey` query. Active reads
 * refetch; the rest are marked stale and refetch when next mounted. So a page
 * needs no refresh code of its own for a change made elsewhere.
 *
 * shortcut: invalidation is by the whole `library` prefix, not by what changed;
 * narrow it to a command-to-keys map when refetch cost shows up. A change made
 * by another window has no event yet: the host would need to emit one.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useEffect, useMemo } from "react"
import { createRefresher, useLibraryEvent } from "./events"
import { ACTIVITY_CHANGED_EVENT, NEW_CAPTURES_EVENT, onLibraryWrite, SCAN_PROGRESS_EVENT } from "./ipc"

/** A burst of changes (a scan's events, a run of writes) becomes one refresh this long after the first. */
const REFRESH_WINDOW_MS = 250

/** Trailing throttle: the first call arms a timer, calls inside the window join it. */
function throttled(run: () => void, windowMs: number): (() => void) & { cancel: () => void } {
  let timer: ReturnType<typeof setTimeout> | null = null
  const call = () => {
    if (timer !== null) return
    timer = setTimeout(() => {
      timer = null
      run()
    }, windowMs)
  }
  call.cancel = () => {
    if (timer !== null) clearTimeout(timer)
    timer = null
  }
  return call
}

/** Mount once, above every page. */
export function useRefreshOnLibraryChange(): void {
  const client = useQueryClient()
  const refresh = useMemo(() => createRefresher(client, () => ["library"]), [client])
  const request = useMemo(() => throttled(() => void refresh(), REFRESH_WINDOW_MS), [refresh])
  useEffect(() => () => request.cancel(), [request])
  useEffect(() => onLibraryWrite(request), [request])
  useLibraryEvent(ACTIVITY_CHANGED_EVENT, request)
  useLibraryEvent(NEW_CAPTURES_EVENT, request)
  useLibraryEvent(SCAN_PROGRESS_EVENT, (event) => {
    if (event.state !== "running") request()
  })
}
