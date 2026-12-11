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

describe("walk stops", () => {
  it("opens the Import sheet at the Import stop and the page of every other stop", async () => {
    const { walkStops } = await import("./walk")
    const { m } = await import("@/lib/i18n")
    const visited: string[] = []
    const steps = walkStops(m, () => true, (to) => visited.push(to))
    for (const step of steps) step.onEnter?.()
    expect(steps.map((s) => s.id)).toEqual(visited)
    // Only the Import stop lifts its card over a layer; the click tests are in e2e/walk-layers.spec.ts.
    expect(steps.filter((s) => s.raised).map((s) => s.id)).toEqual(["/import"])
  })
})
