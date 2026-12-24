import { afterEach, describe, expect, it, vi } from "vitest"
import { createPersisted, STORAGE_KEYS } from "./stored"

const options = {
  key: STORAGE_KEYS.sidebar,
  parse: (raw: string) => (raw === "collapsed" ? true : raw === "expanded" ? false : null),
  serialise: (value: boolean) => (value ? "collapsed" : "expanded"),
  fallback: false,
}

afterEach(() => {
  vi.restoreAllMocks()
  localStorage.clear()
})

describe("createPersisted", () => {
  it("starts from the stored value and writes every change back", () => {
    localStorage.setItem(STORAGE_KEYS.sidebar, "collapsed")
    const store = createPersisted(options)
    expect(store.get()).toBe(true)
    store.set((collapsed) => !collapsed)
    expect(localStorage.getItem(STORAGE_KEYS.sidebar)).toBe("expanded")
  })

  it("falls back for text its parse does not accept", () => {
    localStorage.setItem(STORAGE_KEYS.sidebar, "garbage")
    expect(createPersisted({ ...options, fallback: true }).get()).toBe(true)
  })

  it("fails soft when storage throws: the fallback on read, the value in memory on write", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied")
    })
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("denied")
    })
    const store = createPersisted(options)
    expect(store.get()).toBe(false)
    expect(() => store.set(true)).not.toThrow()
    expect(store.get()).toBe(true)
  })
})
