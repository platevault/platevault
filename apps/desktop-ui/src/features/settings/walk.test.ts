import { readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"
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
  it("gives every stop body text in every shipped locale", async () => {
    const { walkStops } = await import("./walk")
    const { m } = await import("@/lib/i18n")
    const steps = walkStops(m, () => true, () => {})
    expect(steps.length).toBeGreaterThan(0)
    for (const step of steps) expect(step.body?.trim(), `stop ${step.id}`).toBeTruthy()
    const dir = join(import.meta.dirname, "../../../messages")
    const locales = readdirSync(dir).filter((f) => f.endsWith(".json"))
    expect(locales.length).toBeGreaterThan(1)
    for (const file of locales) {
      const catalogue = JSON.parse(readFileSync(join(dir, file), "utf8")) as Record<string, unknown>
      for (const step of steps) {
        const key = `walk_stop_${step.id === "/" ? "home" : step.id.slice(1)}`
        const text = catalogue[key]
        expect(typeof text === "string" && text.trim() !== "", `${file} ${key}`).toBe(true)
      }
    }
  })
})
