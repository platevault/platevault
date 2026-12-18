/**
 * The compare-and-restore rule of `reversible()` (spec 063 FR-029): Undo restores the prior state only while
 * the state still equals what the action left, awaits the durable write, and reports a failure.
 */
import { describe, expect, it, vi } from "vitest"
import type { ActionResult } from "@/api/ipc"
import type { Action, QuickUndo } from "./contracts"
import { reversible, sameState } from "./reversible"

/** As the runner does: ask for the Undo, then run the action. */
async function runWithUndo(action: Action): Promise<QuickUndo> {
  const oneClick = action.quick?.oneClick
  if (!oneClick || !("undo" in oneClick)) throw new Error("not a one-click action")
  const notice = oneClick.undo()
  await action.run?.()
  return notice
}

const ok = <T,>(data: T): ActionResult<T> => ({ ok: true, data })
const refused: ActionResult<never> = {
  ok: false,
  failure: { source: "library", command: "namingSaveIf", error: { code: "persistence_failure", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] } },
}

/** A two-field state the action changes together, as filter Show or Appearance Restore do. */
interface Pair {
  a: string
  b: string
}

function setup({ restore = async (_before: Pair, _after: Pair): Promise<ActionResult<unknown>> => ok(undefined) }: { restore?: (before: Pair, after: Pair) => Promise<ActionResult<unknown>> } = {}) {
  const store: { value: Pair } = { value: { a: "old-a", b: "old-b" } }
  const restored = vi.fn(restore)
  const action = reversible(
    { id: "pair", label: "Pair" },
    async () => {
      store.value = { a: "new-a", b: "new-b" }
      return ok(undefined)
    },
    {
      message: "done",
      command: "namingSaveIf",
      read: async () => ok({ ...store.value }),
      after: () => ({ a: "new-a", b: "new-b" }),
      restore: (before, after) => restored(before, after),
      reread: async () => {},
    },
  )
  const undo = () => runWithUndo(action)
  return { store, restored, undo }
}

describe("reversible: compare-and-restore", () => {
  it("restores every field the action changed, handing restore the prior and the post-action state", async () => {
    const { restored, undo } = setup()
    const notice = await undo()
    expect(notice?.offered?.()).toBe(true)
    expect(await notice?.run()).toMatchObject({ ok: true })
    expect(restored).toHaveBeenCalledWith({ a: "old-a", b: "old-b" }, { a: "new-a", b: "new-b" })
  })

  it("refuses and writes nothing when one field was changed after the action", async () => {
    const { store, restored, undo } = setup()
    const notice = await undo()
    store.value = { ...store.value, b: "saved-later" }
    const result = await notice?.run()
    expect(result).toMatchObject({ ok: false, failure: { source: "library", error: { code: "conflict" } } })
    expect(restored).not.toHaveBeenCalled()
  })

  it("reports a refused write: Undo waits for the durable answer and returns it", async () => {
    const { restored, undo } = setup({ restore: async () => refused })
    const notice = await undo()
    expect(await notice?.run()).toBe(refused)
    expect(restored).toHaveBeenCalledTimes(1)
  })

  it("offers no Undo when the action changed nothing", async () => {
    const store = { value: "same" }
    const action = reversible({ id: "noop", label: "Noop" }, async () => ok(undefined), { message: "done", command: "namingSaveIf", read: async () => ok(store.value), after: (_data, before) => before, restore: async () => ok(undefined), reread: async () => {} })
    expect((await runWithUndo(action)).offered?.()).toBe(false)
  })

  it("does not write when the state cannot be read first", async () => {
    const write = vi.fn(async () => ok(undefined))
    const action = reversible({ id: "unread", label: "Unread" }, write, { message: "done", command: "namingSaveIf", read: async () => refused, after: (_data, before) => before, restore: async () => ok(undefined), reread: async () => {} })
    expect(await action.run?.()).toBe(refused)
    expect(write).not.toHaveBeenCalled()
  })
})

describe("sameState", () => {
  it("compares nested values by structure", () => {
    expect(sameState({ a: [1, { b: 2 }] }, { a: [1, { b: 2 }] })).toBe(true)
    expect(sameState({ a: [1, { b: 2 }] }, { a: [1, { b: 3 }] })).toBe(false)
    expect(sameState([], {})).toBe(false)
    expect(sameState(null, undefined)).toBe(false)
  })
})
