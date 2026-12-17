/**
 * The sheet's words for what moved under it (VSEL-FR-21) and the frames an
 * added session brings (VSEL-FR-14).
 */
import { describe, expect, it } from "vitest"
import type { ApplyBlocker, ApplyPreview_Serialize, NativePathWire } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { includedFrames, plannedFrames, type StaleReason, staleDiff, staleText } from "./apply-words"
import { kindText } from "./words"

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const plan: ApplyPreview_Serialize = { projectId: "p", desiredRevision: 4, appliedGeneration: 1, basisDigest: "a", projectFolder: path("/p"), mode: "copies", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [] }
const capture = (captureKey: string, sessionId: string, state: "included" | "excluded") => ({ captureKey, sessionId, copies: [], inclusion: state === "included" ? ({ state, basis: "usable" } as const) : ({ state, basis: "unusable" } as const), qualityWhenAdded: "usable" as const })

const entry = (name: string) => ({ path: path(`/p/View/${name}.fits`), source: { source: "light" as const, captureKey: name, assetId: name }, placement: { kind: "copy" as const }, sizeBytes: 1 })
const entries = (...names: string[]) => names.map(entry)
const foreign = (name: string) => ({ path: path(name), evidence: undefined }) as unknown as ApplyPreview_Serialize["foreign"][number]
const changed = (name: string): ApplyBlocker => ({ blocker: "original_changed", path: path(name), detail: "" })
const pin = (sessionId: string, kind: "flat" | "dark" = "flat", health: "missing" | "changed" = "missing"): ApplyBlocker => ({ blocker: "pin_drift", sessionId, kind, path: null, health })

const SESSIONS: Record<string, string> = { A: "18 Sep 2026 · Ha", B: "19 Sep 2026 · Ha", C: "20 Sep 2026 · OIII" }
const sessionName = (id: string) => SESSIONS[id] ?? "–"
const lines = (reviewed: ApplyPreview_Serialize, latest: ApplyPreview_Serialize) => staleDiff(reviewed, latest).map((r) => staleText(m, r, sessionName))

const count = (label: string, from: string, to: string) => m.view_stale_count({ label, from, to })
const entryText = (name: string) => `/p/View/${name}.fits`
const changedText = (name: string) => m.apply_blocker_original_changed({ path: name })
const pinText = (sessionId: string, kind: "flat" | "dark" = "flat", health: "missing" | "changed" = "missing") =>
  m.view_stale_blocker({ label: health === "missing" ? m.project_pin_missing({ kind: kindText(m, kind) }) : m.project_pin_changed({ kind: kindText(m, kind) }), where: SESSIONS[sessionId]! })
const next = (p: Partial<ApplyPreview_Serialize>): ApplyPreview_Serialize => ({ ...plan, basisDigest: "b", ...p })

/** Each kind of change between two reads, with the lines the notice must show. Every case's lines differ from every other's. */
const MATRIX: { name: string; reviewed: ApplyPreview_Serialize; latest: ApplyPreview_Serialize; expected: string[] }[] = [
  { name: "entry added", reviewed: { ...plan, entries: entries("a") }, latest: next({ entries: entries("a", "b") }), expected: [count(m.view_entries(), "1", "2")] },
  { name: "entry removed", reviewed: { ...plan, entries: entries("a", "b", "c") }, latest: next({ entries: entries("a", "b") }), expected: [count(m.view_entries(), "3", "2")] },
  { name: "entry replaced 1:1", reviewed: { ...plan, entries: entries("a", "b") }, latest: next({ entries: entries("a", "c") }), expected: [count(m.view_entries(), entryText("b"), entryText("c"))] },
  { name: "entries replaced N:M", reviewed: { ...plan, entries: entries("a", "b") }, latest: next({ entries: entries("c", "d", "e", "f") }), expected: [count(m.view_entries(), "2", "4")] },
  { name: "entries replaced 5:5 keeps none", reviewed: { ...plan, entries: entries("a", "b", "c", "d", "e") }, latest: next({ entries: entries("v", "w", "x", "y", "z") }), expected: [count(m.view_entries(), `${entryText("a")}, ${entryText("b")}, ${entryText("c")} +2`, `${entryText("v")}, ${entryText("w")}, ${entryText("x")} +2`)] },
  { name: "entries and blockers reordered", reviewed: { ...plan, entries: entries("a", "b"), blockers: [pin("A"), pin("B")] }, latest: next({ entries: entries("b", "a"), blockers: [pin("B"), pin("A")] }), expected: [m.view_stale_plan()] },
  { name: "path blocker replaced 1:1", reviewed: { ...plan, blockers: [changed("old-light.fits")] }, latest: next({ desiredRevision: 5, blockers: [changed("new-light.fits")] }), expected: [m.view_stale_revision({ from: "4", to: "5" }), count(m.view_stale_blockers(), changedText("old-light.fits"), changedText("new-light.fits"))] },
  { name: "path blockers 2:2 keeping one", reviewed: { ...plan, blockers: [changed("a"), changed("b")] }, latest: next({ blockers: [changed("b"), changed("c")] }), expected: [count(m.view_stale_blockers(), changedText("a"), changedText("c"))] },
  { name: "blockers N:M", reviewed: { ...plan, blockers: [changed("a"), pin("A")] }, latest: next({ blockers: [pin("C")] }), expected: [count(m.view_stale_blockers(), "2", "1")] },
  { name: "pin_drift moves from session A to B", reviewed: { ...plan, blockers: [pin("A")] }, latest: next({ blockers: [pin("B")] }), expected: [count(m.view_stale_blockers(), pinText("A"), pinText("B"))] },
  { name: "pin_drift moves from session B to C", reviewed: { ...plan, blockers: [pin("B")] }, latest: next({ blockers: [pin("C")] }), expected: [count(m.view_stale_blockers(), pinText("B"), pinText("C"))] },
  { name: "pin_drift in A and B, then B and C", reviewed: { ...plan, blockers: [pin("A"), pin("B")] }, latest: next({ blockers: [pin("B"), pin("C")] }), expected: [count(m.view_stale_blockers(), pinText("A"), pinText("C"))] },
  { name: "pin_drift in one session changes kind", reviewed: { ...plan, blockers: [pin("A", "flat")] }, latest: next({ blockers: [pin("A", "dark")] }), expected: [count(m.view_stale_blockers(), pinText("A", "flat"), pinText("A", "dark"))] },
  { name: "pin_drift in one session changes health", reviewed: { ...plan, blockers: [pin("A", "flat", "changed")] }, latest: next({ blockers: [pin("A", "flat", "missing")] }), expected: [count(m.view_stale_blockers(), pinText("A", "flat", "changed"), pinText("A", "flat", "missing"))] },
  { name: "kept path goes missing", reviewed: plan, latest: next({ keptMissing: [path("k1")] }), expected: [count(m.apply_sheet_kept_missing(), "0", "1")] },
  { name: "missing kept path replaced", reviewed: { ...plan, keptMissing: [path("k1")] }, latest: next({ keptMissing: [path("k2")] }), expected: [count(m.apply_sheet_kept_missing(), "k1", "k2")] },
  { name: "unplaced file replaced", reviewed: { ...plan, foreign: [foreign("f1")] }, latest: next({ foreign: [foreign("f2")] }), expected: [count(m.project_apply_unplaced(), "f1", "f2")] },
  { name: "changed copy replaced", reviewed: { ...plan, changedCopies: [path("c1")] }, latest: next({ changedCopies: [path("c2")] }), expected: [count(m.view_changed_copies(), "c1", "c2")] },
  { name: "revision, unplaced, kept missing and mode at once", reviewed: plan, latest: next({ desiredRevision: 5, mode: "symlinks", keptMissing: [path("n")], foreign: [foreign("f")] }), expected: [m.view_stale_revision({ from: "4", to: "5" }), count(m.project_apply_unplaced(), "0", "1"), count(m.apply_sheet_kept_missing(), "0", "1"), count(m.project_view_mode(), "Copies", "Symlinks")] },
  { name: "basis digest only", reviewed: plan, latest: next({}), expected: [m.view_stale_plan()] },
]

describe("stale reasons (VSEL-FR-21)", () => {
  it.each(MATRIX)("$name", ({ reviewed, latest, expected }) => {
    const shown = lines(reviewed, latest)
    expect(shown).toEqual(expected)
    // A replacement names two different things: what left and what came in.
    for (const line of shown) expect(new Set(line.split(" → ")).size).toBe(line.includes(" → ") ? 2 : 1)
  })

  it("words every case of the matrix differently", () => {
    const shown = MATRIX.filter((c) => c.expected[0] !== m.view_stale_plan()).map((c) => lines(c.reviewed, c.latest).join("\n"))
    expect(new Set(shown).size).toBe(shown.length)
  })

  it("carries each blocker's identity in the reason, not only its words", () => {
    const [reason] = staleDiff({ ...plan, blockers: [pin("A")] }, next({ blockers: [pin("B")] }))
    expect(reason).toEqual<StaleReason>({ reason: "members", part: "blockers", from: 1, to: 1, left: [{ item: "blocker", blocker: pin("A") }], came: [{ item: "blocker", blocker: pin("B") }] })
  })

  it("keeps two sessions apart by id even when their names are not read yet", () => {
    const [reason] = staleDiff({ ...plan, blockers: [pin("A")] }, next({ blockers: [pin("B")] }))
    expect(reason).not.toEqual(staleDiff({ ...plan, blockers: [pin("A")] }, next({ blockers: [pin("A")] }))[0])
  })

  it("compares 10,000 entries, unchanged and replaced, well inside the time budget", () => {
    const many = Array.from({ length: 10_000 }, (_, n) => entry(`light-${n}`))
    const reviewed = { ...plan, entries: many }
    let start = performance.now()
    expect(staleDiff(reviewed, next({ desiredRevision: 5, entries: many.map((e) => ({ ...e })) }))).toEqual([{ reason: "revision", from: 4, to: 5 }])
    const unchanged = performance.now() - start
    start = performance.now()
    const replaced = staleDiff(reviewed, next({ entries: many.map((e, n) => (n % 2 === 0 ? entry(`other-${n}`) : e)) }))
    const changedTime = performance.now() - start
    expect(replaced).toMatchObject([{ reason: "members", part: "entries", from: 10_000, to: 10_000 }])
    expect((replaced[0] as Extract<StaleReason, { reason: "members" }>).came).toHaveLength(5_000)
    // The quadratic scan took 2.8 to 3.0 s at this size; the Set pass takes a few milliseconds.
    expect(unchanged).toBeLessThan(100)
    expect(changedTime).toBeLessThan(100)
  })
})

describe("frames of an added session", () => {
  const captures = [capture("a", "s1", "included"), capture("b", "s1", "excluded"), capture("c", "s1", "included")]

  it("counts only included captures, and none when the Project holds no capture of the session", () => {
    expect(includedFrames(captures)("s1")).toBe(2)
    expect(includedFrames(captures)("s2")).toBeNull()
  })

  it("counts the light entries the plan places, not the stored flags", () => {
    const placed = (captureKey: string) => ({ path: path(captureKey), source: { source: "light" as const, captureKey, assetId: captureKey }, placement: { kind: "copy" as const }, sizeBytes: 1 })
    // Capture c was marked Unusable after it was added: its flag says included but the plan leaves it out.
    expect(plannedFrames(captures, [placed("a")])("s1")).toBe(1)
    expect(plannedFrames(captures, [])("s2")).toBeNull()
  })
})

/** A blocker swap as `staleDiff` gives it: an equal count, the members that left and those that came in. */
const swap = (left: ApplyBlocker[], came: ApplyBlocker[]): StaleReason => ({
  reason: "members",
  part: "blockers",
  from: left.length,
  to: came.length,
  left: left.map((blocker) => ({ item: "blocker", blocker })),
  came: came.map((blocker) => ({ item: "blocker", blocker })),
})
const pinAt = (sessionId: string, at: string | null): ApplyBlocker => ({ blocker: "pin_drift", sessionId, kind: "flat", path: at === null ? null : path(at), health: "missing" })
const flatMissing = m.project_pin_missing({ kind: kindText(m, "flat") })
const tag = (label: string, ...facts: string[]) => facts.reduce((text, where) => m.view_stale_blocker({ label: text, where }), label)

/** The labels a blocker line renders, in order: what left, then what came in. */
const labelsOf = (line: string): string[] => {
  const body = line.slice(`${m.view_stale_blockers()}: `.length)
  return body.split(" → ").flatMap((side) => side.split(", "))
}

describe("stale labels tell different blockers apart (#2396 r4)", () => {
  it("two sessions with the same name add their dates", () => {
    const name = () => "18 Sep · Ha · 300 s"
    const date = (id: string) => (id === "A" ? "18 Sep 2025" : "18 Sep 2026")
    expect(staleText(m, swap([pin("A")], [pin("B")]), name, date)).toBe(count(m.view_stale_blockers(), tag(flatMissing, name(), "18 Sep 2025"), tag(flatMissing, name(), "18 Sep 2026")))
  })

  it("two sessions not read yet add their ids", () => {
    expect(staleText(m, swap([pin("A")], [pin("B")]), () => "–", () => null)).toBe(count(m.view_stale_blockers(), tag(flatMissing, "–", "A"), tag(flatMissing, "–", "B")))
  })

  it("two paths in one session add their file names", () => {
    const reason = swap([pinAt("A", "/cal/one.fit")], [pinAt("A", "/cal/two.fit")])
    expect(staleText(m, reason, sessionName)).toBe(count(m.view_stale_blockers(), tag(flatMissing, SESSIONS.A!, "one.fit"), tag(flatMissing, SESSIONS.A!, "two.fit")))
  })

  it("adds only the facts that differ: two sessions on different nights keep their names alone", () => {
    expect(staleText(m, swap([pinAt("A", "/x/f.fit")], [pinAt("B", "/x/f.fit")]), sessionName, () => "18 Sep 2026")).toBe(count(m.view_stale_blockers(), pinText("A"), pinText("B")))
  })

  it("same file name in two folders adds the full path", () => {
    expect(staleText(m, swap([pinAt("A", "/a/f.fit")], [pinAt("A", "/b/f.fit")]), sessionName)).toBe(count(m.view_stale_blockers(), tag(flatMissing, SESSIONS.A!, "/a/f.fit"), tag(flatMissing, SESSIONS.A!, "/b/f.fit")))
  })

  it("property: for any blocker swap, labels are pairwise distinct whenever the blockers differ", () => {
    // A seeded generator (mulberry32), so a failure replays. Small pools force shared names, nights, file names and sessions.
    let seed = 2396
    const random = () => {
      seed = (seed + 0x6d2b79f5) | 0
      let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296
    }
    const pick = <T,>(items: readonly T[]): T => items[Math.floor(random() * items.length)]!
    const ids = ["s-1", "s-2", "s-3", "s-4"]
    const files = [null, "/c/one.fit", "/c/two.fit", "/d/one.fit"]
    const blocker = (): ApplyBlocker => {
      const sessionId = pick(ids)
      const at = pick(files)
      switch (pick(["pin", "pin", "pin", "unsettled", "correction", "not_ready", "changed", "offline", "leftovers", "running"] as const)) {
        case "pin":
          return { blocker: "pin_drift", sessionId, kind: pick(["flat", "dark"] as const), path: at === null ? null : path(at), health: pick(["missing", "changed"] as const) }
        case "unsettled":
          return { blocker: "calibration_unsettled", sessionId, kinds: pick([["flat"], ["dark"], ["flat", "dark"]] as const).slice() }
        case "correction":
          return { blocker: "correction_undeliverable", sessionId, path: path(at ?? "/c/one.fit"), field: "OBJECT", refusal: "unsupported_format" } as unknown as ApplyBlocker
        case "not_ready":
          return { blocker: "session_not_ready", sessionId, readiness: "unreviewed" } as unknown as ApplyBlocker
        case "changed":
          return { blocker: "original_changed", path: path(at ?? "/c/two.fit"), detail: "" }
        case "offline":
          return { blocker: "original_offline", path: path(at ?? "/c/two.fit"), locationId: pick(["loc-1", "loc-2"]) }
        case "leftovers":
          return { blocker: "leftovers_pending", count: pick([1, 2, 3]) }
        case "running":
          return { blocker: "operation_running", operationId: pick(["op-1", "op-2"]), kind: "apply" }
      }
    }
    const key = (b: ApplyBlocker) => JSON.stringify(b)
    let checked = 0
    for (let run = 0; run < 2_000; run++) {
      const names = new Map(ids.map((id) => [id, pick(["18 Sep · Ha", "18 Sep · Ha", "19 Sep · OIII", "–"])]))
      const nights = new Map(ids.map((id) => [id, pick([null, "18 Sep 2025", "18 Sep 2026"])]))
      const unique = [...new Map(Array.from({ length: 6 }, blocker).map((b) => [key(b), b])).values()]
      const n = Math.floor(unique.length / 2)
      if (n === 0) continue
      const size = Math.min(n, 3)
      const line = staleText(m, swap(unique.slice(0, size), unique.slice(n, n + size)), (id) => names.get(id)!, (id) => nights.get(id)!)
      const labels = labelsOf(line)
      expect(labels, line).toHaveLength(size * 2)
      expect(new Set(labels).size, line).toBe(labels.length)
      checked++
    }
    expect(checked).toBeGreaterThan(1_500)
  })
})
