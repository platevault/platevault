// @vitest-environment node
/**
 * The selection state machine (PRJ-FR-19, VSEL-AC-16): the state table of
 * `addState` and the transitions of `addReducer`, as the slot-xv7s9 r5
 * report lists them.
 */
import { describe, expect, it } from "vitest"
import { type AddModel, addReducer, addState, initialAddModel, MAX_REREADS, type SelectionRead } from "./add-selection"

const at = (revision: number): SelectionRead => ({ available: true, revision })
const OFF: SelectionRead = { available: false, revision: 0 }
const model = (ids: string[], over: Partial<AddModel> = {}): AddModel => ({ ...initialAddModel(), chosen: ids.map((id) => ({ id, label: id })), ...over })
const state = (m: AddModel, reads: Record<string, SelectionRead>, destination = true) => addState(m, { destination, readOf: (id) => reads[id] ?? "reading" })

describe("addState: the state table", () => {
  it.each([
    { name: "nothing chosen", m: model([]), reads: {}, want: { state: "selecting" } },
    { name: "no destination", m: model(["a"]), reads: { a: at(4) }, destination: false, want: { state: "blocked", reason: "destination", ids: [] } },
    { name: "one available", m: model(["a"]), reads: { a: at(4) }, want: { state: "ready", revision: 4 } },
    { name: "all available at one revision", m: model(["a", "b", "c"]), reads: { a: at(5), b: at(5), c: at(5) }, want: { state: "ready", revision: 5 } },
    { name: "one unread", m: model(["a", "b"]), reads: { a: at(4) }, want: { state: "rereading", reread: false } },
    { name: "one offline of three", m: model(["a", "b", "c"]), reads: { a: at(4), b: OFF, c: at(4) }, want: { state: "blocked", reason: "unavailable", ids: ["b"] } },
    { name: "unavailable wins over unread", m: model(["a", "b"]), reads: { b: OFF }, want: { state: "blocked", reason: "unavailable", ids: ["b"] } },
    { name: "a failed read", m: model(["a", "b"]), reads: { a: at(4), b: "failed" }, want: { state: "blocked", reason: "failed", ids: ["b"] } },
    { name: "mixed, re-read owed", m: model(["a", "b"]), reads: { a: at(4), b: at(5) }, want: { state: "rereading", reread: true, mismatch: '[["a",4],["b",5]]' } },
    { name: "mixed after its re-read", m: model(["a", "b"], { armed: false, spent: '[["a",4],["b",5]]', rereads: 1 }), reads: { a: at(4), b: at(5) }, want: { state: "blocked", reason: "mixed", ids: [] } },
    { name: "a new mismatch after a spent re-read", m: model(["a", "b"], { armed: false, spent: '[["a",4],["b",5]]', rereads: 1 }), reads: { a: at(6), b: at(7) }, want: { state: "rereading", reread: true, mismatch: '[["a",6],["b",7]]' } },
    { name: "mixed past the re-read cap", m: model(["a", "b"], { armed: false, spent: "x", rereads: 3 }), reads: { a: at(6), b: at(7) }, want: { state: "blocked", reason: "mixed", ids: [] } },
    { name: "submitting", m: model(["a"], { phase: "submitting" }), reads: { a: at(4) }, want: { state: "submitting" } },
    { name: "done", m: model(["a"], { phase: "done" }), reads: { a: OFF }, want: { state: "done" } },
  ])("$name", ({ m, reads, destination, want }) => {
    expect(state(m, reads as Record<string, SelectionRead>, destination ?? true)).toEqual(want)
  })

  it("is ready exactly when every chosen read is available at one revision and the destination is present (3 sessions x 5 reads x destination)", () => {
    const kinds: SelectionRead[] = [at(4), at(5), OFF, "reading", "failed"]
    for (const destination of [true, false])
      for (const a of kinds)
        for (const b of kinds)
          for (const c of kinds) {
            const reads = [a, b, c]
            const revisions = new Set(reads.map((r) => (typeof r === "object" && r.available ? r.revision : -1)))
            const expected = destination && revisions.size === 1 && !revisions.has(-1)
            const got = state(model(["a", "b", "c"], { armed: false }), { a, b, c }, destination)
            expect(got.state === "ready", JSON.stringify({ destination, reads })).toBe(expected)
          }
  })
})

describe("addReducer: transitions", () => {
  const three = model(["a", "b", "c"])

  it("keeps the chosen set, by id, when the destination changes, and re-arms", () => {
    const next = addReducer({ ...three, armed: false, spent: "x", rereads: 2 }, { type: "destination" })
    expect(next.chosen.map((c) => c.id)).toEqual(["a", "b", "c"])
    expect(next).toMatchObject({ armed: true, spent: null, rereads: 0 })
  })

  it("keys the chosen set by session id", () => {
    const next = addReducer(initialAddModel(), { type: "choose", chosen: [{ id: "a", label: "A" }, { id: "a", label: "A again" }, { id: "b", label: "B" }] })
    expect(next.chosen).toEqual([{ id: "a", label: "A" }, { id: "b", label: "B" }])
  })

  it("fires one re-read per mismatch, coalescing a second one that arrives before the reads settle", () => {
    let m = three
    const mixed = { a: at(4), b: at(5), c: at(5) }
    const owed = state(m, mixed)
    expect(owed).toMatchObject({ state: "rereading", reread: true })
    const mismatch = (owed as { mismatch: string }).mismatch
    m = addReducer(m, { type: "reread", mismatch })
    m = addReducer(m, { type: "reread", mismatch })
    expect(m.rereads).toBe(1)
    expect(state(m, { a: "reading", b: at(5), c: at(5) })).toEqual({ state: "rereading", reread: false })
    expect(state(m, mixed)).toEqual({ state: "blocked", reason: "mixed", ids: [] })
  })

  it("re-reads each distinct mismatch while blocked, and stops at the cap (break-it r5)", () => {
    let m = three
    for (let r = 0; r < MAX_REREADS; r++) {
      const s = state(m, { a: at(r), b: at(r + 10), c: at(r + 10) })
      expect(s).toMatchObject({ state: "rereading", reread: true })
      m = addReducer(m, { type: "reread", mismatch: (s as { mismatch: string }).mismatch })
    }
    expect(state(m, { a: at(99), b: at(100), c: at(100) })).toEqual({ state: "blocked", reason: "mixed", ids: [] })
  })

  it("re-arms on a settled, consistent result, so a later mismatch recovers again (r4 probe 4)", () => {
    let m = addReducer(three, { type: "reread", mismatch: "x" })
    expect(state(m, { a: at(5), b: at(5), c: at(5) }).state).toBe("ready")
    m = addReducer(m, { type: "consistent" })
    expect(m).toMatchObject({ armed: true, spent: null, rereads: 0 })
    expect(state(m, { a: at(5), b: at(6), c: at(6) })).toMatchObject({ state: "rereading", reread: true })
  })

  it("submits only from selecting, and a refused write returns to selecting re-armed; a success is done", () => {
    const sub = addReducer({ ...three, armed: false }, { type: "submit" })
    expect(sub.phase).toBe("submitting")
    expect(addReducer(sub, { type: "submit" })).toBe(sub)
    expect(addReducer(sub, { type: "submitted", ok: false })).toMatchObject({ phase: "selecting", armed: true })
    expect(addReducer(sub, { type: "submitted", ok: true }).phase).toBe("done")
  })

  it("resets to nothing chosen", () => {
    expect(addReducer(three, { type: "reset" })).toEqual(initialAddModel())
  })
})
