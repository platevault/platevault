/**
 * The whole-set reads (Pending work, the rows' Library membership, a Trashed
 * session's frames, the Needs review queue) against a small model of the
 * library that pages as the library does: a keyset cursor over (key, id),
 * never an offset (073 data-model, Paging). Writes land between IPC calls.
 *
 * The contract: every row present for the whole walk is read exactly once, and
 * no row is read twice. A row removed after it was read shifts nothing; a row
 * inserted ahead of the cursor shows on the next walk.
 *
 * The model also answers the pre-r5 protocols (`every`, `offset`, and the
 * offset pages of `library_list_sessions`), so each earlier head's frontend
 * can be run against these tests. The control walks the same writes by offset
 * and breaks the contract, which shows the tests catch the skip.
 */
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { afterEach, describe, expect, it } from "vitest"
import type { SessionBrowseQuery } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import * as queries from "./queries"
import { readReviewQueue } from "./review-queue"

const PAGE = 500
/** The library's own page cap (`MAX_PAGE`). */
const CAP = 1000

interface Rec {
  id: string
  key: number
  matches: boolean
}

type Kind = "insert" | "delete" | "move-in" | "move-out"
const KINDS: readonly Kind[] = ["insert", "delete", "move-in", "move-out"]

/** A seeded xorshift32: a failing seed replays. */
function rng(seed: number) {
  let x = seed || 1
  return (n: number) => {
    x ^= x << 13
    x ^= x >>> 17
    x ^= x << 5
    return (x >>> 0) % n
  }
}

/** The model: records in key order; the set is the matching ones. Between each two matches sits one that does not match, so a move-in has one at every position. */
function model(size: number) {
  const recs: Rec[] = []
  for (let i = 0; i < size; i++) {
    recs.push({ id: `other-${i}`, key: 2 * i, matches: false })
    recs.push({ id: `m-${i}`, key: 2 * i + 1, matches: true })
  }
  const matching = () => recs.filter((r) => r.matches).sort((a, b) => a.key - b.key || a.id.localeCompare(b.id))
  const set = () => matching().map((r) => r.id)
  /** Apply `kind` at the match now at `position` (0-based) in the set. */
  const write = (kind: Kind, position: number) => {
    const at = matching()[position]!
    if (kind === "insert") recs.push({ id: `new-${position}-${recs.length}`, key: at.key - 0.5, matches: true })
    if (kind === "delete") recs.splice(recs.indexOf(at), 1)
    if (kind === "move-out") at.matches = false
    if (kind === "move-in") recs.find((r) => r.key === at.key - 1)!.matches = true
  }
  /** The keyset page after `cursor` ("key:id" of the last row read). */
  const after = (cursor: string | null, limit: number) => {
    const all = matching()
    let start = 0
    if (cursor !== null) {
      const [key, id] = [Number(cursor.slice(0, cursor.indexOf(":"))), cursor.slice(cursor.indexOf(":") + 1)]
      start = all.findIndex((r) => r.key > key || (r.key === key && r.id.localeCompare(id) > 0))
      if (start < 0) start = all.length
    }
    const rows = all.slice(start, start + Math.min(limit === 0 ? CAP : limit, CAP))
    const last = rows.at(-1)
    return { ids: rows.map((r) => r.id), next: start + rows.length < all.length && last ? `${last.key}:${last.id}` : null }
  }
  return { recs, set, write, after }
}
type Model = ReturnType<typeof model>

const slice = (ids: string[], offset: number, limit: number) => ids.slice(offset, offset + Math.min(limit === 0 ? CAP : limit, CAP))

/** Answer every protocol the reads have used from `m`; `between(calls)` runs after each answered paging call. */
function host(m: Model, between: (calls: number) => void) {
  let calls = 0
  const done = <T>(answer: T): T => {
    calls += 1
    between(calls)
    return answer
  }
  const call = (cmd: string, args?: unknown) => {
    const a = (args ?? {}) as Record<string, unknown>
    if (cmd === "library_sessions_browse") {
      const query = a.query as SessionBrowseQuery & { every?: boolean; offset?: number }
      const status = { all: 0, needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }
      const reply = (ids: string[], next: string | null) => ({ rows: ids.map((id) => ({ session: { id } })), total: m.set().length, groups: [], facets: { status, rig: [], withIssues: 0 }, next })
      if (query.every === true) return done(reply(m.set(), null))
      if (typeof query.offset === "number") return done(reply(slice(m.set(), query.offset, query.limit), null))
      const page = m.after(query.after ?? null, query.limit)
      return done(reply(page.ids, page.next))
    }
    if (cmd === "library_trashed_assets") {
      const frames = (ids: string[]) => ids.map((id) => ({ asset: { id }, sessionId: "s", episode: { assetId: id } }))
      if (typeof a.offset === "number") return done(frames(slice(m.set(), a.offset, a.limit as number)))
      if (a.limit === undefined && a.after === undefined) return done(frames(m.set()))
      const page = m.after((a.after as string | null) ?? null, a.limit as number)
      return done({ rows: frames(page.ids), next: page.next })
    }
    if (cmd === "library_list_sessions") return done(slice(m.set(), a.offset as number, a.limit as number).map((id) => ({ session: { id } })))
    if (cmd === "pix_session_intake") return { blockers: [{ blocker: "not_ready", readiness: "needs_review" }] }
    return null
  }
  mockIPC(call)
  return call
}

/** Why `got` breaks the contract, or null: each of `stable` once, nothing twice. */
function broken(got: string[], stable: string[]): string | null {
  if (new Set(got).size !== got.length) return "a row read twice"
  const seen = new Set(got)
  const missed = stable.find((id) => !seen.has(id))
  return missed === undefined ? null : `${missed} present throughout, never read`
}

/** Every frame of `sessionId`, the way the page reads them: page after page on the cursor (or, at a pre-r5 head, its own read). */
async function readFrames(sessionId: string): Promise<string[]> {
  const q = queries as Record<string, unknown>
  if (typeof q.trashedFramesQuery === "function") {
    const options = queries.trashedFramesQuery(sessionId)
    const ids: string[] = []
    let param: string | null = options.initialPageParam
    for (;;) {
      const page = await options.queryFn!({ pageParam: param } as never)
      ids.push(...page.rows.map((f) => f.asset.id))
      const next = options.getNextPageParam(page, [page], param, [param])
      if (!next) return ids
      param = next
    }
  }
  const legacy = q.trashedAssetsQuery as (id: string) => { queryKey: readonly unknown[]; queryFn: () => Promise<{ asset: { id: string } }[]> }
  return (await createQueryClient().fetchQuery(legacy(sessionId))).map((f) => f.asset.id)
}

const readBrowse = async () => (await createQueryClient().fetchQuery(queries.allSessionsBrowseQuery({}))).rows.map((r) => r.session.id)
const readQueue = () => readReviewQueue(createQueryClient())
type Read = () => Promise<string[]>
const READS: [string, Read][] = [
  ["Pending and membership (browse)", readBrowse],
  ["Trashed frames", () => readFrames("s")],
  ["Needs review", readQueue],
]

/** One write `kind` at `position` after IPC call `after` (0 is before the read), `writes` times. */
interface Case {
  size: number
  kind: Kind
  position: number
  after: number
  writes?: number
}

/** Run `read` over the model with `c`'s write; the rows present throughout are the set before, less any the write removed. */
async function run(c: Case, read: Read): Promise<string | null> {
  const m = model(c.size)
  const apply = () => {
    for (let i = 0; i < (c.writes ?? 1); i++) m.write(c.kind, c.position)
  }
  const before = m.set()
  if (c.after === 0) apply()
  host(m, (calls) => {
    if (calls === c.after) apply()
  })
  const got = await read()
  const after = new Set(m.set())
  return broken(got, before.filter((id) => after.has(id)))
}

/** Positions at the start and before, at and after each page boundary inside a set of `size`. */
const around = (size: number) => [0, ...[PAGE, 2 * PAGE].flatMap((b) => [b - 1, b, b + 1])].filter((p) => p < size)
const SIZES = [501, 999, 1000, 1001]
const CASES: Case[] = SIZES.flatMap((size) => KINDS.flatMap((kind) => around(size).flatMap((position) => [0, 1, 2].map((after) => ({ size, kind, position, after })))))
const label = (c: Case) => `${c.kind} at ${c.position} of ${c.size}, after call ${c.after}`

/** One seeded walk: random inserts (anywhere in key order) and removals between paging calls. Returns why it broke the contract, or null. */
async function randomWalk(seed: number, read: Read): Promise<string | null> {
  const next = rng(seed)
  const m = model(501 + next(1100))
  const removed = new Set<string>()
  const initial = m.set()
  host(m, () => {
    for (let i = next(4); i > 0; i--) {
      if (next(2) === 0) m.recs.push({ id: `ins-${seed}-${m.recs.length}`, key: next(2 * 1600) + 0.25, matches: true })
      else {
        const set = m.set()
        if (set.length === 0) continue
        const pick = set[next(set.length)]
        const gone = m.recs.find((r) => r.id === pick)!
        gone.matches = false
        removed.add(gone.id)
      }
    }
  })
  const got = await read()
  const why = broken(got, initial.filter((id) => !removed.has(id)))
  return why === null ? null : `seed ${seed}: ${why}`
}

afterEach(() => clearMocks())

describe("whole-set reads keep the keyset contract under a write at every page edge", () => {
  for (const [name, read] of READS.slice(0, 2)) {
    it.each(CASES.map((c) => [label(c), c] as const))(`${name}: %s`, async (_, c) => {
      expect(await run(c, read)).toBeNull()
    })
  }
})

describe("property: random inserts and removals between pages", () => {
  for (const [name, read] of READS) {
    it(`${name}: every row present for the whole walk is read exactly once`, async () => {
      const failed: string[] = []
      for (let seed = 1; seed <= (name === "Needs review" ? 12 : 40); seed++) {
        const why = await randomWalk(seed, read)
        if (why) failed.push(why)
      }
      expect(failed).toEqual([])
    }, 60_000)
  }
})

describe("r3 and r4 probes", () => {
  it("r3 Pending: 999 matches, two more arrive ahead of them after the first page", async () => {
    const c: Case = { size: 999, kind: "insert", position: 0, after: 1, writes: 2 }
    expect(await run(c, readBrowse)).toBeNull()
  })

  it("r3 Trashed: 501 frames, frame 1 is put back after the first page", async () => {
    const c: Case = { size: 501, kind: "move-out", position: 0, after: 1 }
    expect(await run(c, () => readFrames("s"))).toBeNull()
  })

  it("r4 Needs review: 501 eligible sessions, session 1 is removed after the first reply", async () => {
    const m = model(501)
    host(m, (calls) => {
      if (calls === 1) m.write("delete", 0)
    })
    const queue = await readQueue()
    expect(queue.filter((id) => id === "m-500")).toHaveLength(1)
    expect(broken(queue, m.set())).toBeNull()
  }, 30_000)
})

describe("control: offset paging breaks the contract on the same writes", () => {
  type Call = ReturnType<typeof host>
  /** Browse pages by offset until a short page. */
  function offsetBrowse(call: Call): string[] {
    const ids: string[] = []
    for (;;) {
      const page = call("library_sessions_browse", { query: { offset: ids.length, limit: PAGE } }) as { rows: { session: { id: string } }[] }
      ids.push(...page.rows.map((r) => r.session.id))
      if (page.rows.length < PAGE) return ids
    }
  }
  /** Trashed pages by offset until a short page. */
  function offsetFrames(call: Call): string[] {
    const ids: string[] = []
    for (;;) {
      const next = call("library_trashed_assets", { sessionId: "s", offset: ids.length, limit: PAGE }) as { asset: { id: string } }[]
      ids.push(...next.map((f) => f.asset.id))
      if (next.length < PAGE) return ids
    }
  }
  /** The pre-r5 Needs review loop: `library_list_sessions` pages by offset. */
  function offsetQueue(call: Call): string[] {
    const ids: string[] = []
    for (;;) {
      const page = call("library_list_sessions", { offset: ids.length, limit: PAGE }) as { session: { id: string } }[]
      ids.push(...page.map((s) => s.session.id))
      if (page.length < PAGE) return ids
    }
  }
  /** The `host` the pager calls directly, with `randomWalk`'s writes. */
  function offsetWalk(seed: number, pager: (call: Call) => string[]): string | null {
    const next = rng(seed)
    const m = model(501 + next(1100))
    const removed = new Set<string>()
    const initial = m.set()
    const call = host(m, () => {
      for (let i = next(4); i > 0; i--) {
        if (next(2) === 0) m.recs.push({ id: `ins-${seed}-${m.recs.length}`, key: next(2 * 1600) + 0.25, matches: true })
        else {
          const set = m.set()
          if (set.length === 0) continue
          const pick = set[next(set.length)]
          const gone = m.recs.find((r) => r.id === pick)!
          gone.matches = false
          removed.add(gone.id)
        }
      }
    })
    return broken(pager(call), initial.filter((id) => !removed.has(id)))
  }

  it("fails the property for browse, Trashed and Needs review", () => {
    for (const pager of [offsetBrowse, offsetFrames, offsetQueue]) {
      const failed = Array.from({ length: 40 }, (_, i) => offsetWalk(i + 1, pager)).filter((why) => why !== null)
      expect(failed.length, pager.name).toBeGreaterThan(0)
    }
  })

  it("fails r4's Needs review shape: session 501 is skipped", () => {
    const m = model(501)
    const call = host(m, (calls) => {
      if (calls === 1) m.write("delete", 0)
    })
    expect(offsetQueue(call)).not.toContain("m-500")
  })
})
