import { afterEach, describe, expect, it, vi } from "vitest"

afterEach(() => {
  vi.unstubAllGlobals()
  vi.resetModules()
})

describe("walk with blocked storage", () => {
  it("stays ended across two setup exits and still replays", async () => {
    const blocked = {
      getItem: () => {
        throw new Error("blocked")
      },
      setItem: () => {
        throw new Error("blocked")
      },
    }
    vi.stubGlobal("localStorage", blocked)
    const walk = await import("./walk")
    walk.startWalk()
    expect(walk.walkIsOpen()).toBe(true)
    walk.finishWalk()
    walk.startWalk()
    expect(walk.walkIsOpen()).toBe(false)
    walk.startWalk()
    expect(walk.walkIsOpen()).toBe(false)
    walk.openWalk()
    expect(walk.walkIsOpen()).toBe(true)
  })

  it("stays ended when reads work but writes throw", async () => {
    vi.stubGlobal("localStorage", {
      getItem: () => null,
      setItem: () => {
        throw new Error("quota")
      },
    })
    const walk = await import("./walk")
    walk.startWalk()
    expect(walk.walkIsOpen()).toBe(true)
    walk.finishWalk()
    walk.startWalk()
    expect(walk.walkIsOpen()).toBe(false)
  })
})
