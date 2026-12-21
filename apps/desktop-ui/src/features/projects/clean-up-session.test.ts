// @vitest-environment node
/**
 * The Clean up review session as a transition matrix: every way into the review against every outcome of its check.
 * In each cell nothing is selectable until the row's own check in this session passes, and no row or tick from an
 * earlier session counts.
 */
import { describe, expect, it } from "vitest"
import type { CleanUpEntry, CleanUpReview, NativePathWire } from "@/api/ipc"
import { type Checked, isSelectable, nextSessionId, reviewSession, rowState, type RowState, selectedIds } from "./clean-up-session"

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const SHA = "ab".repeat(32)
const idOf = (e: CleanUpEntry) => e.path.display

const copy = (over: Partial<CleanUpEntry> = {}): CleanUpEntry => ({
  path: path("View/Ha/Light_001.fits"),
  kind: { kind: "placed", seq: 1, placement: { kind: "copy" } },
  sizeBytes: 2048,
  otherProjects: [],
  retainedOriginal: { evidence: "on_record", root: path("/Astro"), path: path("/Astro/Light_001.fits"), sizeBytes: 2048, sha256: SHA },
  evidence: { identity: null, sha256: SHA, linkTarget: null },
  action: { action: "trash" },
  preselected: true,
  ...over,
})
const review = (entries: CleanUpEntry[]): CleanUpReview => ({ projectId: "p", desiredRevision: 1, generation: 1, digest: "d", locations: [], entries })

type Read = { data: Checked | undefined; isSuccess: boolean; isError: boolean; isFetching: boolean }
const settled = (data: Checked): Read => ({ data, isSuccess: true, isError: false, isFetching: false })
const fetching = (data: Checked | undefined): Read => ({ data, isSuccess: data !== undefined, isError: false, isFetching: true })

/** The earlier session every route leaves behind: one passed copy, ticked, under its own opening and check. */
function earlier() {
  const opening = nextSessionId()
  const row = copy()
  const result: Checked = { opening, check: nextSessionId(), review: review([row]) }
  return { opening, row, result }
}

/** Each way in: the opening it runs under, and what the cache can still hand it while its own check is pending. */
const routes: Record<string, (prior: ReturnType<typeof earlier>) => { opening: number; pending: Read }> = {
  // A first opening has nothing cached.
  open: () => ({ opening: nextSessionId(), pending: fetching(undefined) }),
  // Reopen, return to the Project and a remount get a new opening; a cache above the router may still hold the earlier one.
  reopen: (p) => ({ opening: nextSessionId(), pending: fetching(p.result) }),
  return_to_project: (p) => ({ opening: nextSessionId(), pending: fetching(p.result) }),
  remount: (p) => ({ opening: nextSessionId(), pending: settled(p.result) }),
  // A new verification (Retry, a conflict re-read, a library event) keeps the opening; its earlier result stays while it fetches.
  new_verify: (p) => ({ opening: p.opening, pending: fetching(p.result) }),
}

/** Each outcome of this session's own check of the row. */
const outcomes: Record<string, { row: CleanUpEntry | null; read: (opening: number, row: CleanUpEntry | null) => Read; state: RowState }> = {
  passes: { row: copy(), read: (o, r) => settled({ opening: o, check: nextSessionId(), review: review([r!]) }), state: "checked_pass" },
  fails: {
    row: copy({ preselected: false, action: { action: "blocked", reason: { code: "kept_copy_unproven", detail: "changed", nowAt: null } } }),
    read: (o, r) => settled({ opening: o, check: nextSessionId(), review: review([r!]) }),
    state: "checked_fail",
  },
  no_original: {
    row: copy({ preselected: false, retainedOriginal: { evidence: "missing" } }),
    read: (o, r) => settled({ opening: o, check: nextSessionId(), review: review([r!]) }),
    state: "blocked",
  },
  read_fails: { row: null, read: () => ({ data: undefined, isSuccess: false, isError: true, isFetching: false }), state: "checked_fail" },
}

describe("Clean up review session", () => {
  it("is none with no opening, so nothing is selectable", () => {
    const p = earlier()
    const session = reviewSession(null, settled(p.result))
    expect(rowState(session, p.row)).toBe("none")
    expect(isSelectable(session, p.row)).toBe(false)
    expect(selectedIds(session, null, idOf)).toEqual([])
  })

  for (const [route, enter] of Object.entries(routes)) {
    for (const [outcome, check] of Object.entries(outcomes)) {
      it(`${route} then the check ${outcome}: nothing is selectable until this session's own check passes`, () => {
        const p = earlier()
        const { opening, pending } = enter(p)
        // Pending: the earlier row and its ticks are never offered.
        const waiting = reviewSession(opening, pending)
        expect(waiting.state).toBe("pending")
        expect(isSelectable(waiting, p.row)).toBe(false)
        expect(selectedIds(waiting, { check: p.result.check, ids: [idOf(p.row)] }, idOf)).toEqual([])
        // Settled: only this session's own row has a checked state, and only a pass is selectable.
        const now = reviewSession(opening, check.read(opening, check.row))
        if (check.row) {
          expect(rowState(now, check.row)).toBe(check.state)
          expect(isSelectable(now, check.row)).toBe(check.state === "checked_pass")
        } else {
          expect(now.state).toBe("failed")
        }
        expect(isSelectable(now, p.row)).toBe(false)
        // Ticks made against the earlier check do not carry: an untick there does not untick here.
        const own = check.state === "checked_pass" && check.row ? [idOf(check.row)] : []
        expect(selectedIds(now, { check: p.result.check, ids: [] }, idOf)).toEqual(own)
      })
    }
  }

  it("never takes a result stamped for another opening as its own", () => {
    const p = earlier()
    const session = reviewSession(nextSessionId(), settled(p.result))
    expect(session.state).toBe("pending")
    expect(isSelectable(session, p.row)).toBe(false)
  })

  it("keeps the user's ticks for the check they were made on", () => {
    const row = copy()
    const opening = nextSessionId()
    const result: Checked = { opening, check: nextSessionId(), review: review([row]) }
    const session = reviewSession(opening, settled(result))
    expect(selectedIds(session, null, idOf)).toEqual([idOf(row)])
    expect(selectedIds(session, { check: result.check, ids: [] }, idOf)).toEqual([])
  })
})
