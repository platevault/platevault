import { useSyncExternalStore } from "react"

/**
 * The notification history behind the status bar's bell (063 FR-038): every
 * `toast()`, newest first, with the count not yet seen. The list is kept in
 * this webview's local storage, so it survives a restart; Activity keeps the
 * durable history. Each message is stored as the words shown when it was
 * raised, so it keeps that language after a language change.
 * shortcut: a backend log with message keys would lift that limit.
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

const KEY = "platevault.notifications"

function load(): HistoryState {
  try {
    const raw = localStorage.getItem(KEY)
    const stored = raw ? (JSON.parse(raw) as { entries?: unknown; unread?: unknown }) : null
    if (!stored || !Array.isArray(stored.entries)) return { entries: [], unread: 0 }
    const entries = stored.entries
      .filter((e): e is HistoryEntry => !!e && typeof e.id === "number" && typeof e.message === "string" && typeof e.at === "string" && (e.href === undefined || typeof e.href === "string"))
      .slice(0, LIMIT)
    const unread = typeof stored.unread === "number" && stored.unread > 0 ? Math.min(Math.floor(stored.unread), entries.length) : 0
    return { entries, unread }
  } catch {
    return { entries: [], unread: 0 }
  }
}

let state: HistoryState = load()
let nextId = state.entries.reduce((max, e) => Math.max(max, e.id), 0) + 1
const listeners = new Set<() => void>()

function set(next: HistoryState) {
  state = next
  try {
    localStorage.setItem(KEY, JSON.stringify(next))
  } catch {
    // Storage full or blocked: the history still works for this window.
  }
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
