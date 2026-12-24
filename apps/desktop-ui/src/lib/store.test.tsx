import { act, renderHook } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { createStore } from "./store"

describe("createStore", () => {
  it("replaces the value, derives it from the previous one and tells listeners until they unsubscribe", () => {
    const store = createStore(1)
    const listener = vi.fn()
    const unsubscribe = store.subscribe(listener)
    store.set(2)
    store.set((n) => n + 1)
    expect(store.get()).toBe(3)
    expect(listener).toHaveBeenCalledTimes(2)
    unsubscribe()
    store.set(4)
    expect(listener).toHaveBeenCalledTimes(2)
  })

  it("re-renders a hook with the value, or with what its selector reads", () => {
    const store = createStore<ReadonlyMap<string, number>>(new Map([["a", 1]]))
    const whole = renderHook(() => store.use())
    const one = renderHook(() => store.use((all) => all.get("a") ?? null))
    expect(one.result.current).toBe(1)
    act(() => store.set(new Map([["a", 2]])))
    expect(one.result.current).toBe(2)
    expect(whole.result.current.get("a")).toBe(2)
  })
})
