import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { UndoToken } from "@/api/ipc"
import { undoable } from "./reversible"

const TOKEN: UndoToken = { id: "00000000-0000-4000-8000-000000000001", store: "library", entity: "naming/light", afterVersion: 2 }

afterEach(() => clearMocks())

/** Runs `action` once and returns its Undo, as the one-click runner does. */
async function runOnce(action: ReturnType<typeof undoable>) {
  const quick = action.quick?.oneClick
  const undo = quick && "undo" in quick ? quick.undo() : undefined
  await action.run?.()
  return undo
}

describe("undoable (063 FR-029)", () => {
  it("Undo sends the write's token and nothing else, then re-reads", async () => {
    const sent: unknown[] = []
    mockIPC((command, args) => {
      if (command === "library_undo") sent.push(args)
      return null
    })
    const reread = vi.fn(async () => {})
    const undo = await runOnce(undoable({ id: "x", label: "X" }, async () => ({ ok: true, data: TOKEN }), { message: "done", reread }))
    expect(undo?.offered?.()).toBe(true)
    expect((await undo?.run())?.ok).toBe(true)
    expect(sent).toEqual([{ token: TOKEN }])
    expect(reread).toHaveBeenCalledTimes(1)
  })

  it("offers no Undo when the write changed nothing", async () => {
    const undo = await runOnce(undoable({ id: "x", label: "X" }, async () => ({ ok: true, data: null }), { message: "done", reread: async () => {} }))
    expect(undo?.offered?.()).toBe(false)
  })

  it("a store that queues its own writes sends the token through `send`", async () => {
    const send = vi.fn(async () => ({ ok: true as const, data: null }))
    const undo = await runOnce(undoable({ id: "x", label: "X" }, async () => ({ ok: true, data: { ...TOKEN, store: "preferences" } }), { message: "done", send, reread: async () => {} }))
    await undo?.run()
    expect(send).toHaveBeenCalledWith({ ...TOKEN, store: "preferences" })
  })

  it("a stale refusal is the Undo's answer, and re-reads", async () => {
    mockIPC(() => Promise.reject({ code: "conflict", identity: null, scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }))
    const reread = vi.fn(async () => {})
    const undo = await runOnce(undoable({ id: "x", label: "X" }, async () => ({ ok: true, data: TOKEN }), { message: "done", reread }))
    const result = await undo?.run()
    expect(result?.ok).toBe(false)
    await vi.waitFor(() => expect(reread).toHaveBeenCalled())
  })
})
