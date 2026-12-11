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
  })
})

describe("walk over the Import sheet", () => {
  it("draws its scrim and card above the sheet's layer, so Next takes the click", async () => {
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} })
    const { createElement } = await import("react")
    const { render } = await import("@testing-library/react")
    const { CoachWalk } = await import("@/components/app/walk")
    const { container } = render(createElement(CoachWalk, { steps: [{ id: "a", title: "A", body: "b", anchors: ["body"] }], onEnd: () => undefined, waitFrames: 1 }))
    const root = container.querySelector("[data-coach-walk]") ?? document.querySelector("[data-coach-walk]")
    const z = /z-\[(\d+)\]/.exec(root?.className ?? "")
    expect(Number(z?.[1])).toBeGreaterThan(50)
  })
})
