// @vitest-environment node
import { describe, expect, it } from "vitest"
import { afterRead, afterWrite, undoOf } from "./rig-ownership"

type R = { name: string; focal: number }
const FIELDS = ["name", "focal"] as const

describe("rig ownership", () => {
  it("owns what a write changed, keeping the first value it replaced", () => {
    const first = afterWrite<R, (typeof FIELDS)[number]>({}, FIELDS, { name: "A", focal: 250 }, { name: "A", focal: 500 })
    const second = afterWrite<R, (typeof FIELDS)[number]>(first.owned, FIELDS, { name: "A", focal: 500 }, { name: "B", focal: 400 })
    expect(second.owned).toEqual({ name: { committed: "B", replaced: "A" }, focal: { committed: 400, replaced: 250 } })
    expect(undoOf<R>(second.owned, FIELDS, { name: "B", focal: 400 })).toEqual({ name: "A", focal: 250 })
  })

  it("lets go of a field another editor saved since, and names it", () => {
    const { owned } = afterWrite<R, (typeof FIELDS)[number]>({}, FIELDS, { name: "A", focal: 250 }, { name: "A", focal: 500 })
    const read = afterRead<R, (typeof FIELDS)[number]>(owned, FIELDS, { name: "A", focal: 600 })
    expect(read).toEqual({ owned: {}, yielded: ["focal"] })
    expect(undoOf<R>(read.owned, FIELDS, { name: "B", focal: 600 })).toEqual({ name: "B", focal: 600 })
  })

  it("lets go quietly of a field back at the value it replaced, and of a write that undid itself", () => {
    const { owned } = afterWrite<R, (typeof FIELDS)[number]>({}, FIELDS, { name: "A", focal: 250 }, { name: "A", focal: 500 })
    expect(afterRead<R, (typeof FIELDS)[number]>(owned, FIELDS, { name: "A", focal: 250 })).toEqual({ owned: {}, yielded: [] })
    expect(afterWrite<R, (typeof FIELDS)[number]>(owned, FIELDS, { name: "A", focal: 500 }, { name: "A", focal: 250 }).owned).toEqual({})
  })

  it("keeps a saved empty value as the one to restore", () => {
    type C = { camera: string | null }
    const first = afterWrite<C, "camera">({}, ["camera"], { camera: null }, { camera: "A" })
    const second = afterWrite<C, "camera">(first.owned, ["camera"], { camera: "A" }, { camera: "B" })
    expect(second.owned).toEqual({ camera: { committed: "B", replaced: null } })
    const read = afterRead<C, "camera">(second.owned, ["camera"], { camera: "B" })
    expect(undoOf<C>(read.owned, ["camera"], { camera: "B" })).toEqual({ camera: null })
  })
})
