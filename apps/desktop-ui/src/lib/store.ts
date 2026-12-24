/**
 * A module-level external store for `useSyncExternalStore`: one value, a
 * listener set, and the hook. State is replaced, never mutated, so a hook's
 * snapshot changes only when `set` ran. A keyed store holds a `ReadonlyMap`
 * and copies it on write; `use` takes a selector for one entry.
 */
import { useSyncExternalStore } from "react"

export interface Store<T> {
  get(): T
  /** Replace the value, or derive it from the previous one, then tell every listener. */
  set(next: T | ((previous: T) => T)): void
  subscribe(listener: () => void): () => void
  /** The value, or what `select` reads from it. `select` must return a stable value for an unchanged state. */
  use(): T
  use<S>(select: (state: T) => S): S
}

export function createStore<T>(initial: T): Store<T> {
  let current = initial
  const listeners = new Set<() => void>()
  const subscribe = (listener: () => void) => {
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
    }
  }
  return {
    get: () => current,
    set(next) {
      current = typeof next === "function" ? (next as (previous: T) => T)(current) : next
      for (const listener of listeners) listener()
    },
    subscribe,
    use<S>(select?: (state: T) => S) {
      return useSyncExternalStore(subscribe, () => (select ? select(current) : (current as unknown as S)))
    },
  } as Store<T>
}
