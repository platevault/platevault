/**
 * A store kept in local storage (`createPersisted`) and the one list of the
 * keys this webview writes (`STORAGE_KEYS`). Storage can be missing or
 * refuse access (private mode, a full quota): a failed read gives the
 * fallback and a failed write leaves the value in memory until the window
 * reloads, so no caller needs a try/catch. The other stores that read
 * local storage by hand join this list as they move onto `createPersisted`.
 */
import { createStore, type Store } from "./store"

export const STORAGE_KEYS = {
  sidebar: "platevault.sidebar",
} as const

export type StorageKey = (typeof STORAGE_KEYS)[keyof typeof STORAGE_KEYS]

interface Persisted<T> {
  key: StorageKey
  /** The stored text as a value, or null when it is not one this version wrote. */
  parse: (raw: string) => T | null
  serialise: (value: T) => string
  fallback: T
}

export function createPersisted<T>({ key, parse, serialise, fallback }: Persisted<T>): Store<T> {
  const store = createStore(read())

  function read(): T {
    try {
      const raw = localStorage.getItem(key)
      return (raw === null ? null : parse(raw)) ?? fallback
    } catch {
      return fallback
    }
  }

  return {
    ...store,
    set(next) {
      store.set(next)
      try {
        localStorage.setItem(key, serialise(store.get()))
      } catch {
        // Storage refused: the value applies until the window reloads.
      }
    },
  }
}
