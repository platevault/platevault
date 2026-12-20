/**
 * The sheet's words for what moved under it (VSEL-FR-21) and the frames an
 * added session brings (VSEL-FR-14).
 */
import { describe, expect, it } from "vitest"
import { setLocale } from "@/app/preferences"
import type { ApplyBlocker, ApplyPreview_Serialize, NativePathWire, OriginalChange, SessionReadiness } from "@/api/ipc"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { applyBlocker, includedFrames, plannedFrames, type StaleReason, staleDiff, staleText } from "./apply-words"
import { kindText } from "./words"

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
/** A Unix path whose bytes are no UTF-8: the library's `display` reads U+FFFD for each. */
const bytes = (...payload: number[]): NativePathWire => ({ encoding: "unix-bytes", payload, display: new TextDecoder().decode(new Uint8Array(payload)) })
const plan: ApplyPreview_Serialize = { projectId: "p", desiredRevision: 4, appliedGeneration: 1, basisDigest: "a", projectFolder: path("/p"), mode: "copies", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [] }
const capture = (captureKey: string, sessionId: string, state: "included" | "excluded") => ({ captureKey, sessionId, copies: [], inclusion: state === "included" ? ({ state, basis: "usable" } as const) : ({ state, basis: "unusable" } as const), qualityWhenAdded: "usable" as const })

const entry = (name: string) => ({ path: path(`/p/View/${name}.fits`), source: { source: "light" as const, captureKey: name, assetId: name }, placement: { kind: "copy" as const }, sizeBytes: 1 })
const entries = (...names: string[]) => names.map(entry)
const foreign = (name: string) => ({ path: path(name), evidence: undefined }) as unknown as ApplyPreview_Serialize["foreign"][number]
const changed = (name: string): ApplyBlocker => ({ blocker: "original_changed", path: path(name), change: "changed" })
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
    // The quadratic scan took 2.8 to 3.0 s at this size; the Set pass takes a few milliseconds. The
    // budget sits well below the quadratic time and well above a loaded worker's pauses: under a
    // full parallel run, 100 ms failed on a busy host with the Set pass unchanged (PR #2428 r7).
    expect(unchanged).toBeLessThan(1_000)
    expect(changedTime).toBeLessThan(1_000)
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
/** The two sides of a changed-copies line. */
const copySides = (line: string): string[] => line.slice(`${m.view_changed_copies()}: `.length).split(" → ")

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

  it("same session whose readiness step changes adds the step (#2396 r5)", () => {
    const notReady = (readiness: SessionReadiness): ApplyBlocker => ({ blocker: "session_not_ready", sessionId: "A", readiness })
    const label = m.view_blocker_not_ready({ name: SESSIONS.A! })
    expect(staleText(m, swap([notReady("needs_target")], [notReady("needs_rig")]), sessionName)).toBe(count(m.view_stale_blockers(), tag(label, m.sessions_filter_needs_target()), tag(label, m.sessions_rig_needs_review())))
  })

  it("a folder clash that moves to other groups names the groups (#2396 r5, r6)", () => {
    const clash = (name: string, other: string): ApplyBlocker => ({ blocker: "folder_clash", clash: "shared_folder", name, other, folder: `GROUP_${name}` })
    const shared = (name: string, other: string) => m.apply_blocker_folder_clash({ name, other })
    expect(staleText(m, swap([clash("Ha", "HA")], [clash("Oiii", "OIII")]), sessionName)).toBe(count(m.view_stale_blockers(), shared("Ha", "HA"), shared("Oiii", "OIII")))
  })

  it("a folder clash reads in Portuguese with no log line (#2396 r6)", () => {
    const clash: ApplyBlocker = { blocker: "folder_clash", clash: "shared_folder", name: "Ha", other: "HA", folder: "GROUP_Ha" }
    setLocale("pt-BR")
    try {
      expect(applyBlocker(m, clash, sessionName, { to: "/settings/locations" }).label).toBe("Ha e HA usariam a mesma pasta: renomeie um")
    } finally {
      setLocale(DEFAULT_LOCALE)
    }
  })

  it("two paths whose bytes are no UTF-8 read differently, though the library displays both as U+FFFD (#2396 r6)", () => {
    const occupied = (at: NativePathWire): ApplyBlocker => ({ blocker: "building_occupied", path: at })
    expect(bytes(0x2f, 0xfe).display).toBe(bytes(0x2f, 0xff).display)
    expect(staleText(m, swap([occupied(bytes(0x2f, 0xfe))], [occupied(bytes(0x2f, 0xff))]), sessionName)).toBe(
      count(m.view_stale_blockers(), m.apply_blocker_building_occupied({ path: "/\\xFE" }), m.apply_blocker_building_occupied({ path: "/\\xFF" })),
    )
  })

  it("every way an original differs words apart on one path (#2396 r3)", () => {
    const on = (change: OriginalChange): string => applyBlocker(m, { blocker: "original_changed", path: path("a"), change }, sessionName, { to: "/settings/locations" }).label
    expect(on("changed")).toBe(m.apply_blocker_original_changed({ path: "a" }))
    expect(on("unreadable")).toBe(m.apply_blocker_original_unreadable({ path: "a" }))
    expect(on("trashed")).toBe(m.apply_blocker_original_trashed({ path: "a" }))
    expect(on("retired")).toBe(m.apply_blocker_original_retired({ path: "a" }))
    expect(new Set(("changed unreadable trashed retired".split(" ") as OriginalChange[]).map(on)).size).toBe(4)
  })

  it("a valid path spelled like an escape still reads apart from the bytes it spells", () => {
    const occupied = (at: NativePathWire): ApplyBlocker => ({ blocker: "building_occupied", path: at })
    const [before, after] = labelsOf(staleText(m, swap([occupied(path("/\\xFE"))], [occupied(bytes(0x2f, 0xfe))]), sessionName))
    expect(before).not.toBe(after)
  })

  it("a changed copy replaced by another the library displays alike is a change, worded apart", () => {
    expect(lines({ ...plan, changedCopies: [bytes(0x2f, 0xfe)] }, next({ changedCopies: [bytes(0x2f, 0xff)] }))).toEqual([count(m.view_changed_copies(), "/\\xFE", "/\\xFF")])
  })

  it("a Windows path with an unpaired surrogate reads it as an escape", () => {
    const at: NativePathWire = { encoding: "windows-utf16", payload: [0x43, 0x3a, 0x5c, 0xd800], display: "C:\\\uFFFD" }
    expect(applyBlocker(m, { blocker: "building_occupied", path: at }, sessionName, { to: "/settings/locations" }).label).toBe(m.apply_blocker_building_occupied({ path: "C:\\\\\\u{D800}" }))
  })

  it("a changed copy replaced by a file named like its escape reads apart, as does one replaced by a file with a byte-order mark (#2396 r7)", () => {
    const literal = path("/\\xFE")
    expect(lines({ ...plan, changedCopies: [bytes(0x2f, 0xfe)] }, next({ changedCopies: [literal] }))).toEqual([count(m.view_changed_copies(), "/\\xFE", "/\\\\xFE")])
    const marked = bytes(0x2f, 0xef, 0xbb, 0xbf, 0xfe)
    const [before, after] = copySides(lines({ ...plan, changedCopies: [bytes(0x2f, 0xfe)] }, next({ changedCopies: [marked] }))[0]!)
    expect(before).toBe("/\\xFE")
    expect(after).toBe("/\\u{FEFF}\\xFE")
    setLocale("pt-BR")
    try {
      const [ptBefore, ptAfter] = copySides(lines({ ...plan, changedCopies: [bytes(0x2f, 0xfe)] }, next({ changedCopies: [literal] }))[0]!)
      expect(ptBefore).not.toBe(ptAfter)
    } finally {
      setLocale(DEFAULT_LOCALE)
    }
  })

  it.each(["en-GB", "pt-BR"] as const)("property: any two different Unix paths read apart as changed copies in %s", (locale) => {
    setLocale(locale)
    try {
      const alphabet = [0x2f, 0x5c, 0x78, 0x46, 0x45, 0xfe, 0xff, 0xef, 0xbb, 0xbf]
      let state = 7
      const draw = () => alphabet[(state = (Math.imul(state, 1103515245) + 12345) >>> 0) % alphabet.length]!
      for (let i = 0; i < 400; i++) {
        const one = bytes(0x2f, ...Array.from({ length: 1 + (i % 5) }, draw))
        const two = bytes(0x2f, ...Array.from({ length: 1 + ((i >> 2) % 5) }, draw))
        if (one.payload.join() === two.payload.join()) continue
        const [before, after] = copySides(lines({ ...plan, changedCopies: [one] }, next({ changedCopies: [two] }))[0]!)
        expect(before).not.toBe(after)
      }
    } finally {
      setLocale(DEFAULT_LOCALE)
    }
  })

  it("changed copies that read the same text in two encodings are told apart by their payload", () => {
    const unix: NativePathWire = { encoding: "unix-bytes", payload: [0x41], display: "A" }
    const windows: NativePathWire = { encoding: "windows-utf16", payload: [0x41], display: "A" }
    const [before, after] = copySides(lines({ ...plan, changedCopies: [unix] }, next({ changedCopies: [windows] }))[0]!)
    expect(before).not.toBe(after)
  })

  describe("property: blockers that differ in any field word differently", () => {
    // A seeded generator (mulberry32), so a failure replays. Small pools force shared names, nights, file names and sessions.
    let seed = 2396
    const random = () => {
      seed = (seed + 0x6d2b79f5) | 0
      let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296
    }
    const pick = <T,>(items: readonly T[]): T => items[Math.floor(random() * items.length)]!
    const ids = ["s-1", "s-2", "s-3"]
    // Two raw-byte paths the library displays alike, and a valid one spelled like their escape.
    const at = () => pick([path("/c/one.fit"), path("/c/two.fit"), path("/d/one.fit"), bytes(0x2f, 0xfe), bytes(0x2f, 0xff), path("/\\xFE")])
    /** The library's English log line: never shown, so it is no part of a blocker's identity. */
    const LOG = "BACKEND-ENGLISH the processing location is unavailable"
    const detail = () => pick(["", LOG])
    const group = () => pick(["Ha", "HA", "Oiii"])
    // Every tag with every field it carries, each drawn from a small pool of valid wire values.
    const make: Record<ApplyBlocker["blocker"], () => ApplyBlocker> = {
      project_locked: () => ({ blocker: "project_locked", lifecycle: pick(["open", "closing", "closed", "archived"] as const) }),
      operation_running: () => ({ blocker: "operation_running", operationId: pick(["op-1", "op-2"]), kind: pick(["apply", "copy_to_output", "clean_up", "trash", "archive"] as const) }),
      no_processing_location: () => ({ blocker: "no_processing_location" }),
      processing_location_unavailable: () => ({ blocker: "processing_location_unavailable", path: at(), detail: detail() }),
      project_folder_occupied: () => ({ blocker: "project_folder_occupied", path: at() }),
      symlinks_unavailable: () => ({ blocker: "symlinks_unavailable" }),
      links_unsupported: () => ({ blocker: "links_unsupported", path: at() }),
      original_offline: () => ({ blocker: "original_offline", path: at(), locationId: pick(["loc-1", "loc-2"]) }),
      original_changed: () => ({ blocker: "original_changed", path: at(), change: pick(["changed", "unreadable", "trashed", "retired"] as const) }),
      pin_drift: () => ({ blocker: "pin_drift", sessionId: pick(ids), kind: pick(["bias", "dark", "flat"] as const), path: random() < 0.3 ? null : at(), health: pick(["intact", "changed", "missing"] as const) }),
      calibration_unsettled: () => ({ blocker: "calibration_unsettled", sessionId: pick(ids), kinds: pick([["flat"], ["dark"], ["bias"], ["flat", "dark"]] as const).slice() }),
      folder_clash: () => {
        const clash = pick(["shared_folder", "group_name", "filter_name"] as const)
        return clash === "shared_folder" ? { blocker: "folder_clash", clash, name: group(), other: group(), folder: pick(["GROUP_Ha", "PANEL_Ha"]) } : { blocker: "folder_clash", clash, name: group(), other: null, folder: null }
      },
      entry_name_refused: () => ({ blocker: "entry_name_refused", path: at(), name: pick(["CON.fits", "NUL.fits"]) }),
      leftovers_pending: () => ({ blocker: "leftovers_pending", count: pick([1, 2, 3]) }),
      building_occupied: () => ({ blocker: "building_occupied", path: at() }),
      correction_undeliverable: () => ({
        blocker: "correction_undeliverable",
        sessionId: pick(ids),
        path: at(),
        field: pick(["object", "filter", "OBJECT"]),
        refusal: pick(["unsupported_format", "no_header", "no_keyword", "no_value", "not_printable_ascii", "not_a_number", "too_long", "image_in_extension", "hierarch_alias", "xisf_layout"] as const),
      }),
      view_unreadable: () => ({ blocker: "view_unreadable", path: at(), reason: pick(["trash_failed", "write_failed", "interrupted"] as const) }),
      session_not_ready: () => ({ blocker: "session_not_ready", sessionId: pick(ids), readiness: pick(["needs_target", "needs_rig", "needs_review", "ready"] as const) }),
      unsupported_capability: () => ({ blocker: "unsupported_capability", capability: pick(["input", "layout", "configuration", "recognized_output"] as const) }),
    }
    const tags = Object.keys(make) as ApplyBlocker["blocker"][]
    const key = (b: ApplyBlocker) => JSON.stringify(b, (k, v: unknown) => (k === "detail" || k === "display" ? undefined : v))
    const fieldsOf = (b: ApplyBlocker) => Object.keys(b).filter((k) => k !== "blocker" && k !== "detail")
    /** `base` with some fields taken from another blocker of its tag: one field alone, or any subset of them. */
    const mutate = (base: ApplyBlocker, alone: boolean): { blocker: ApplyBlocker; changed: string[] } => {
      const other = make[base.blocker]() as Record<string, unknown>
      const fields = fieldsOf(base)
      const taken = alone ? (fields.length > 0 ? [pick(fields)] : []) : fields.filter(() => random() < 0.5)
      const blocker = { ...base, ...Object.fromEntries(taken.map((f) => [f, other[f]])) } as ApplyBlocker
      return { blocker, changed: taken.filter((f) => JSON.stringify(other[f]) !== JSON.stringify((base as Record<string, unknown>)[f])) }
    }
    const readers = () => {
      const names = new Map(ids.map((id) => [id, pick(["18 Sep · Ha", "18 Sep · Ha", "19 Sep · OIII", "–"])]))
      const nights = new Map(ids.map((id) => [id, pick([null, "18 Sep 2025", "18 Sep 2026"])]))
      return { name: (id: string) => names.get(id)!, date: (id: string) => nights.get(id)! }
    }
    const every = [...new Set(tags.flatMap((t) => fieldsOf(make[t]())))]

    it("a changed blocker's before and after labels differ, whichever fields changed", () => {
      const alone = new Set<string>()
      for (let run = 0; run < 4_000; run++) {
        const base = make[pick(tags)]()
        const { blocker: after, changed } = mutate(base, run % 2 === 0)
        if (key(after) === key(base)) continue
        const { name, date } = readers()
        const line = staleText(m, swap([base], [after]), name, date)
        const [before, now] = labelsOf(line)
        expect(before, line).not.toBe(now)
        if (changed.length === 1) alone.add(changed[0]!)
      }
      // Each field was the only difference in some pair.
      expect([...alone].sort()).toEqual([...every].sort())
    })

    it("labels in one notice are pairwise distinct whenever the blockers differ", () => {
      let checked = 0
      for (let run = 0; run < 3_000; run++) {
        // Near neighbours of one blocker, so most share its label and only some fields differ.
        const base = make[pick(tags)]()
        const near = [base, ...Array.from({ length: 5 }, (_, i) => (random() < 0.2 ? make[pick(tags)]() : mutate(base, i % 2 === 0).blocker))]
        const unique = [...new Map(near.map((b) => [key(b), b])).values()]
        const n = Math.floor(unique.length / 2)
        if (n === 0) continue
        const size = Math.min(n, 3)
        const { name, date } = readers()
        const line = staleText(m, swap(unique.slice(0, size), unique.slice(n, n + size)), name, date)
        const labels = labelsOf(line)
        expect(labels, line).toHaveLength(size * 2)
        expect(new Set(labels).size, line).toBe(labels.length)
        checked++
      }
      expect(checked).toBeGreaterThan(1_500)
    })

    it("no Portuguese label or stale line carries the library's English (#2396 r6)", () => {
      // The library's log sentences for the blockers that once carried them in `detail`.
      const english = [LOG, "would share the folder", "rename one", "leaves no folder name", "changed since it was added", "can't be read"]
      setLocale("pt-BR")
      try {
        for (let run = 0; run < 1_000; run++) {
          const base = make[tags[run % tags.length]!]()
          const after = mutate(base, false).blocker
          const { name, date } = readers()
          const words = [applyBlocker(m, base, name, { to: "/settings/locations" }).label, staleText(m, swap([base], [after]), name, date)]
          for (const text of words) for (const phrase of english) expect(text, text).not.toContain(phrase)
        }
      } finally {
        setLocale(DEFAULT_LOCALE)
      }
    })
  })
})
