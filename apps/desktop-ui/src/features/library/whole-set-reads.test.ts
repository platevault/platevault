/**
 * The whole-set reads (Pending work, the rows' Library membership, a Trashed
 * session's frames) against a small model of the library: an ordered set that a
 * write changes while the read runs. Each write (insert, delete, move into the
 * set, move out of it) lands at the start and before, at and after each page boundary, before the
 * read, between its first and second IPC call, or between its second and third.
 * The read must return the matching set as it stood at one point: wholly before
 * the write or wholly after it, each match once, its total its own length.
 *
 * The control reads the same matrix page by page, one IPC call per page, as the
 * reads did before r4: it returns a set that matched at no single point, which
 * shows the matrix catches the skip.
 */
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { afterEach, describe, expect, it } from "vitest"
import type { SessionBrowseQuery } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { allSessionsBrowseQuery, trashedAssetsQuery } from "./queries"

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

/** The model: records in key order; the set is the matching ones. Between each two matches sits one that does not match, so a move-in has one at every position. */
function model(size: number) {
  const recs: Rec[] = []
  for (let i = 0; i < size; i++) {
    recs.push({ id: `other-${i}`, key: 2 * i, matches: false })
    recs.push({ id: `m-${i}`, key: 2 * i + 1, matches: true })
  }
  const set = () => recs.filter((r) => r.matches).sort((a, b) => a.key - b.key).map((r) => r.id)
  /** Apply `kind` at the match now at `position` (0-based) in the set. */
  const write = (kind: Kind, position: number) => {
    const at = recs.filter((r) => r.matches).sort((a, b) => a.key - b.key)[position]!
    if (kind === "insert") recs.push({ id: `new-${position}-${recs.length}`, key: at.key - 0.5, matches: true })
    if (kind === "delete") recs.splice(recs.indexOf(at), 1)
    if (kind === "move-out") at.matches = false
    if (kind === "move-in") recs.find((r) => r.key === at.key - 1)!.matches = true
  }
  return { set, write }
}

/** Positions at the start and before, at and after each page boundary inside a set of `size`. */
const around = (size: number) => [0, ...[PAGE, 2 * PAGE].flatMap((b) => [b - 1, b, b + 1])].filter((p) => p < size)

interface Case {
  size: number
  kind: Kind
  position: number
  /** The write lands after this many IPC calls: 0 is before the read. */
  after: number
  /** How many times the write is applied at `position` (default 1). */
  writes?: number
}

const SIZES = [501, 999, 1000, 1001]
const CASES: Case[] = SIZES.flatMap((size) => KINDS.flatMap((kind) => around(size).flatMap((position) => [0, 1, 2].map((after) => ({ size, kind, position, after })))))

/** Serve `command` from the model, paging as the library does; the write lands after `after` calls. Returns the sets that matched at one point and the handler the IPC mock answers with. */
function serve(c: Case, command: string, reply: (ids: string[], args: Record<string, unknown>) => unknown) {
  const m = model(c.size)
  const before = m.set()
  const writes = c.writes ?? 1
  const apply = (target: ReturnType<typeof model>) => {
    for (let i = 0; i < writes; i++) target.write(c.kind, c.position)
  }
  if (c.after === 0) apply(m)
  const consistent = c.after === 0 ? [m.set()] : [before, (() => {
    const probe = model(c.size)
    apply(probe)
    return probe.set()
  })()]
  let calls = 0
  const call = (cmd: string, args?: unknown) => {
    if (cmd !== command) return null
    const answer = reply(m.set(), (args ?? {}) as Record<string, unknown>)
    calls += 1
    if (calls === c.after) apply(m)
    return answer
  }
  mockIPC(call)
  return { consistent, call }
}

const page = (ids: string[], offset: number, limit: number) => ids.slice(offset, offset + Math.min(limit === 0 ? CAP : limit, CAP))

/** A browse reply: `every` holds the whole set, else one capped page; the total is the set's size at that read. */
function browse(ids: string[], args: Record<string, unknown>) {
  const query = args.query as SessionBrowseQuery
  const rows = (query.every === true ? ids : page(ids, query.offset, query.limit)).map((id) => ({ session: { id } }))
  const status = { all: ids.length, needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0 }
  return { rows, total: ids.length, groups: [], facets: { status, rig: [], withIssues: 0 } }
}

/** A Trashed frames reply: without `offset` the whole set, else one capped page. */
function frames(ids: string[], args: Record<string, unknown>) {
  const rows = typeof args.offset === "number" ? page(ids, args.offset, args.limit as number) : ids
  return rows.map((id) => ({ asset: { id }, sessionId: "s", episode: { assetId: id } }))
}

/** True when `got` is one of the `consistent` sets, in order, each match once. */
const atOnePoint = (got: string[], consistent: string[][]) => new Set(got).size === got.length && consistent.some((set) => set.length === got.length && set.every((id, i) => got[i] === id))

const label = (c: Case) => `${c.kind} at ${c.position} of ${c.size}, after call ${c.after}`

afterEach(() => clearMocks())

describe("whole-set reads hold the matching set at one point under any write", () => {
  it.each(CASES.map((c) => [label(c), c] as const))("Pending and membership (browse): %s", async (_, c) => {
    const { consistent } = serve(c, "library_sessions_browse", browse)
    const read = await createQueryClient().fetchQuery(allSessionsBrowseQuery({}))
    const got = read.rows.map((r) => r.session.id)
    expect(atOnePoint(got, consistent)).toBe(true)
    expect(read.total).toBe(got.length)
  })

  it.each(CASES.map((c) => [label(c), c] as const))("Trashed frames: %s", async (_, c) => {
    const { consistent } = serve(c, "library_trashed_assets", frames)
    const read = await createQueryClient().fetchQuery(trashedAssetsQuery("s"))
    expect(atOnePoint(read.map((f) => f.asset.id), consistent)).toBe(true)
  })
})

describe("r3 probes", () => {
  it("Pending: 999 matches, two more arrive ahead of them after the first page", async () => {
    const c: Case = { size: 999, kind: "insert", position: 0, after: 1, writes: 2 }
    const { consistent } = serve(c, "library_sessions_browse", browse)
    const read = await createQueryClient().fetchQuery(allSessionsBrowseQuery({}))
    const got = read.rows.map((r) => r.session.id)
    expect(got).toContain("m-998")
    expect(atOnePoint(got, consistent)).toBe(true)
  })

  it("Trashed: 501 frames, frame 1 is put back after the first page", async () => {
    const c: Case = { size: 501, kind: "move-out", position: 0, after: 1 }
    const { consistent } = serve(c, "library_trashed_assets", frames)
    const read = await createQueryClient().fetchQuery(trashedAssetsQuery("s"))
    const got = read.map((f) => f.asset.id)
    expect(got).toContain("m-500")
    expect(atOnePoint(got, consistent)).toBe(true)
  })
})

describe("control: page-by-page reads skip a match the matrix moves across a page edge", () => {
  type Call = (cmd: string, args?: unknown) => unknown
  /** The pre-r4 browse loop: pages of 500 until a short one or the first page's total. */
  function pagedBrowse(call: Call): string[] {
    type Page = { rows: { session: { id: string } }[]; total: number }
    const first = call("library_sessions_browse", { query: { offset: 0, limit: PAGE } }) as Page
    const rows = [...first.rows]
    let last = first.rows.length
    while (last === PAGE && rows.length < first.total) {
      const next = call("library_sessions_browse", { query: { offset: rows.length, limit: PAGE } }) as Page
      rows.push(...next.rows)
      last = next.rows.length
    }
    return rows.map((r) => r.session.id)
  }

  /** The pre-r4 Trashed loop: pages of 500 until a short one. */
  function pagedFrames(call: Call): string[] {
    const all: string[] = []
    for (;;) {
      const next = call("library_trashed_assets", { sessionId: "s", offset: all.length, limit: PAGE }) as { asset: { id: string } }[]
      all.push(...next.map((f) => f.asset.id))
      if (next.length < PAGE) return all
    }
  }

  it("fails some cases for both reads, including r3's two shapes", () => {
    const failed = { browse: [] as string[], frames: [] as string[] }
    for (const c of CASES) {
      const browsed = serve(c, "library_sessions_browse", browse)
      if (!atOnePoint(pagedBrowse(browsed.call), browsed.consistent)) failed.browse.push(label(c))
      const trashed = serve(c, "library_trashed_assets", frames)
      if (!atOnePoint(pagedFrames(trashed.call), trashed.consistent)) failed.frames.push(label(c))
    }
    expect(failed.browse.length).toBeGreaterThan(0)
    expect(failed.frames.length).toBeGreaterThan(0)
    // r3 finding 2: a frame ahead of the page edge leaves after the first page.
    expect(failed.frames).toContain("move-out at 0 of 501, after call 1")
    // r3 finding 1: a match arrives ahead of the edge after the first page.
    expect(failed.browse).toContain("insert at 0 of 999, after call 1")
  })
})
