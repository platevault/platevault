import { useSyncExternalStore } from "react"

/**
 * The notification history behind the status bar's bell (063 FR-038): every
 * `toast()` of this window, newest first, with the count not yet seen. It
 * lives for the window's lifetime; Activity keeps the durable history.
 */
export interface HistoryEntry {
  id: number
  message: string
  /** ISO time the notification arrived. */
  at: string
  /** The surface that owns the outcome; absent when none does. */
  href?: string
}

/** The newest notifications kept. */
const LIMIT = 12

interface HistoryState {
  entries: readonly HistoryEntry[]
  unread: number
}

let state: HistoryState = { entries: [], unread: 0 }
let nextId = 1
const listeners = new Set<() => void>()

function set(next: HistoryState) {
  state = next
  for (const listener of listeners) listener()
}

/** Records one notification as unread. */
export function recordNotification(message: string, now: Date = new Date(), href?: string): void {
  set({ entries: [{ id: nextId++, message, at: now.toISOString(), href }, ...state.entries].slice(0, LIMIT), unread: Math.min(state.unread + 1, LIMIT) })
}

/** The history was opened: all of it is seen. */
export function markNotificationsRead(): void {
  if (state.unread > 0) set({ ...state, unread: 0 })
}

/** Empties the history; for tests. */
export function resetNotificationHistory(): void {
  nextId = 1
  set({ entries: [], unread: 0 })
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useNotificationHistory(): HistoryState {
  return useSyncExternalStore(subscribe, () => state)
}
