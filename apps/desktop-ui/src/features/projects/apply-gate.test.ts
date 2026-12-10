import { describe, expect, it } from "vitest"
import type { ProjectInputs_Serialize } from "@/api/ipc"
import { canApply, canRetry, type Gate, type GateEvent, gateReducer, openGate } from "./apply-gate"

const rows = (revision: number) => ({ desired: { revision } }) as unknown as ProjectInputs_Serialize
const run = (...events: GateEvent[]) => events.reduce(gateReducer, openGate)
const fresh = rows(2)
const old = rows(1)

describe("Apply gate", () => {
  it("opens with nothing read: no Apply, no Retry", () => {
    const gate = run({ type: "open" })
    expect(gate).toEqual({ phase: "opening", background: false })
    expect(canApply(gate)).toBe(false)
    expect(canRetry(gate)).toBe(false)
  })

  it("cold open: a View read in flight at open resolving first never enables Apply", () => {
    const gate = run({ type: "open" }, { type: "issue", token: 1 }, { type: "background-success", rows: old })
    expect(gate.phase).toBe("loading")
    expect(canApply(gate)).toBe(false)
    const ready = gateReducer(gate, { type: "result", token: 1, ok: true, rows: fresh })
    expect(ready).toEqual({ phase: "ready", token: 1, rows: fresh, background: false })
    expect(canApply(ready)).toBe(true)
  })

  it("warm cache: an old refresh finishing after open is ignored, the sheet's own read enables Apply", () => {
    const loading = run({ type: "open" }, { type: "issue", token: 1 }, { type: "background-success", rows: old })
    expect(canApply(loading)).toBe(false)
    expect(gateReducer(loading, { type: "result", token: 1, ok: true, rows: fresh })).toMatchObject({ phase: "ready", rows: fresh })
  })

  it("ignores a result for a token that is no longer current", () => {
    const gate = run({ type: "open" }, { type: "issue", token: 1 }, { type: "issue", token: 2 }, { type: "result", token: 1, ok: true, rows: old })
    expect(gate).toEqual({ phase: "loading", token: 2, background: false })
    expect(gateReducer(gate, { type: "result", token: 1, ok: false, error: "x" })).toBe(gate)
    expect(gateReducer(gate, { type: "result", token: 2, ok: true, rows: fresh })).toMatchObject({ phase: "ready", token: 2, rows: fresh })
  })

  it("ignores a result before the sheet issued its read", () => {
    const gate = run({ type: "open" })
    expect(gateReducer(gate, { type: "result", token: 1, ok: true, rows: old })).toBe(gate)
  })

  it("failed, then Retry: loading without Retry, then ready", () => {
    const failed = run({ type: "open" }, { type: "issue", token: 1 }, { type: "result", token: 1, ok: false, error: "boom" })
    expect(failed).toEqual({ phase: "failed", token: 1, error: "boom", background: false })
    expect(canRetry(failed)).toBe(true)
    expect(canApply(failed)).toBe(false)
    const retrying = gateReducer(failed, { type: "issue", token: 2 })
    expect(canRetry(retrying)).toBe(false)
    expect(canApply(retrying)).toBe(false)
    // The failed read's late duplicate does not undo the retry.
    expect(gateReducer(retrying, { type: "result", token: 1, ok: false, error: "boom" })).toBe(retrying)
    const ready = gateReducer(retrying, { type: "result", token: 2, ok: true, rows: fresh })
    expect(canApply(ready)).toBe(true)
    expect(canRetry(ready)).toBe(false)
  })

  it("failed, then a background read started after open succeeds: ready, Retry hidden", () => {
    const failed = run({ type: "open" }, { type: "issue", token: 1 }, { type: "result", token: 1, ok: false, error: "boom" })
    const started = gateReducer(failed, { type: "background-start" })
    expect(started).toMatchObject({ phase: "failed", background: true })
    expect(canRetry(started)).toBe(true)
    const ready = gateReducer(started, { type: "background-success", rows: fresh })
    expect(ready).toEqual({ phase: "ready", token: 1, rows: fresh, background: false })
    expect(canApply(ready)).toBe(true)
    expect(canRetry(ready)).toBe(false)
  })

  it("failed, then a background read with no start after open succeeds: still failed", () => {
    const failed = run({ type: "open" }, { type: "issue", token: 1 }, { type: "result", token: 1, ok: false, error: "boom" })
    expect(gateReducer(failed, { type: "background-success", rows: old })).toEqual(failed)
  })

  it("a failed background read moves nothing and stops counting", () => {
    const ready = run({ type: "open" }, { type: "issue", token: 1 }, { type: "result", token: 1, ok: true, rows: fresh }, { type: "background-start" }, { type: "background-error" })
    expect(ready).toEqual({ phase: "ready", token: 1, rows: fresh, background: false })
    expect(gateReducer(ready, { type: "background-success", rows: old })).toEqual(ready)
    expect(gateReducer(ready, { type: "background-error" })).toBe(ready)
  })

  it("a newer background read replaces the rows of a ready gate", () => {
    const newer = rows(3)
    const gate = run({ type: "open" }, { type: "issue", token: 1 }, { type: "result", token: 1, ok: true, rows: fresh }, { type: "background-start" }, { type: "background-success", rows: newer })
    expect(gate).toMatchObject({ phase: "ready", rows: newer })
  })

  it("a background start before the sheet issues its read does not count", () => {
    const gate = run({ type: "open" }, { type: "background-start" }, { type: "issue", token: 1 }, { type: "background-success", rows: fresh })
    expect(canApply(gate)).toBe(false)
  })

  it("a background read finishing before the sheet issued its read does not count", () => {
    const gate = run({ type: "open" }, { type: "background-start" }, { type: "background-success", rows: old })
    expect(gate).toEqual(openGate)
  })

  it("close then reopen: the old open's reads and background start no longer count", () => {
    const before: Gate = run({ type: "open" }, { type: "issue", token: 1 }, { type: "background-start" })
    const reopened = run({ type: "open" }, { type: "issue", token: 1 }, { type: "background-start" }, { type: "open" }, { type: "issue", token: 2 })
    expect(before.background).toBe(true)
    expect(reopened).toEqual({ phase: "loading", token: 2, background: false })
    expect(gateReducer(reopened, { type: "result", token: 1, ok: true, rows: old })).toBe(reopened)
    expect(gateReducer(reopened, { type: "background-success", rows: old })).toEqual(reopened)
    expect(canApply(gateReducer(reopened, { type: "result", token: 2, ok: true, rows: fresh }))).toBe(true)
  })

  it("a new read (Show latest) ignores a background read that started before it", () => {
    const ready = run({ type: "open" }, { type: "issue", token: 1 }, { type: "result", token: 1, ok: true, rows: fresh }, { type: "background-start" })
    const loading = gateReducer(ready, { type: "issue", token: 2 })
    expect(loading).toEqual({ phase: "loading", token: 2, background: false })
    expect(gateReducer(loading, { type: "background-success", rows: old })).toEqual(loading)
    expect(canApply(gateReducer(loading, { type: "background-success", rows: old }))).toBe(false)
    expect(canApply(gateReducer(loading, { type: "result", token: 2, ok: true, rows: fresh }))).toBe(true)
  })

  it("a background read that starts after the new read still counts", () => {
    const gate = run({ type: "open" }, { type: "issue", token: 1 }, { type: "issue", token: 2 }, { type: "background-start" }, { type: "background-success", rows: fresh })
    expect(canApply(gate)).toBe(true)
  })
})
