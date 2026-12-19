/** The shared Add to Project selection model (astro_plan-xv7s9 r4): chosen set x availability x revision mix. */
import { describe, expect, it } from "vitest"
import { addSelection, type SelectionRead } from "./add-selection"

const at = (revision: number): SelectionRead => ({ available: true, revision })
const gone: SelectionRead = { available: false, revision: 0 }
const reads = (map: Record<string, SelectionRead>) => (id: string) => map[id]

describe("addSelection", () => {
  it.each([
    { name: "nothing chosen", chosen: [], map: {}, want: { state: "subject" } },
    { name: "nothing chosen ignores reads", chosen: [], map: { a: gone }, want: { state: "subject" } },
    { name: "one available", chosen: ["a"], map: { a: at(4) }, want: { state: "ready", revision: 4 } },
    { name: "all available, one revision", chosen: ["a", "b", "c"], map: { a: at(5), b: at(5), c: at(5) }, want: { state: "ready", revision: 5 } },
    { name: "one unread", chosen: ["a", "b"], map: { a: at(4) }, want: { state: "reading" } },
    { name: "mixed revisions", chosen: ["a", "b", "c"], map: { a: at(4), b: at(5), c: at(5) }, want: { state: "mixed" } },
    { name: "one of three unavailable", chosen: ["a", "b", "c"], map: { a: at(5), b: gone, c: at(5) }, want: { state: "unavailable", ids: ["b"] } },
    { name: "all unavailable is not subject", chosen: ["a", "b"], map: { a: gone, b: gone }, want: { state: "unavailable", ids: ["a", "b"] } },
    { name: "unavailable wins over unread", chosen: ["a", "b"], map: { a: gone }, want: { state: "unavailable", ids: ["a"] } },
    { name: "unavailable wins over mixed", chosen: ["a", "b", "c"], map: { a: at(4), b: at(5), c: gone }, want: { state: "unavailable", ids: ["c"] } },
    { name: "unread wins over mixed", chosen: ["a", "b", "c"], map: { a: at(4), b: at(5) }, want: { state: "reading" } },
  ] as const)("$name", ({ chosen, map, want }) => {
    expect(addSelection(chosen, reads(map))).toEqual(want)
  })

  it("never drops a chosen session: ready only with every chosen one read and available", () => {
    const chosen = ["a", "b", "c"]
    for (const a of [at(4), at(5), gone, undefined])
      for (const b of [at(4), at(5), gone, undefined])
        for (const c of [at(4), at(5), gone, undefined]) {
          const got = addSelection(chosen, reads({ a, b, c } as Record<string, SelectionRead>))
          const all = [a, b, c]
          const ok = all.every((r) => r?.available) && new Set(all.map((r) => r!.revision)).size === 1
          expect(got.state === "ready").toBe(ok)
        }
  })
})
