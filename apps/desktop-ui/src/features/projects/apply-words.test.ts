/**
 * The sheet's words for what moved under it (VSEL-FR-21) and the frames an
 * added session brings (VSEL-FR-14).
 */
import { describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { includedFrames, plannedFrames, staleReasons } from "./apply-words"

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const plan: ApplyPreview_Serialize = { projectId: "p", desiredRevision: 4, appliedGeneration: 1, basisDigest: "a", projectFolder: path("/p"), mode: "copies", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [] }
const capture = (captureKey: string, sessionId: string, state: "included" | "excluded") => ({ captureKey, sessionId, copies: [], inclusion: state === "included" ? ({ state, basis: "usable" } as const) : ({ state, basis: "unusable" } as const), qualityWhenAdded: "usable" as const })

describe("staleReasons", () => {
  it("names each part of the plan that differs", () => {
    const latest = { ...plan, desiredRevision: 5, basisDigest: "b", mode: "symlinks" as const, keptMissing: [path("n")], foreign: [{ path: path("f"), evidence: undefined } as unknown as ApplyPreview_Serialize["foreign"][number]] }
    expect(staleReasons(m, plan, latest)).toEqual([
      m.view_stale_revision({ from: "4", to: "5" }),
      m.view_stale_count({ label: m.project_apply_unplaced(), from: "0", to: "1" }),
      m.view_stale_count({ label: m.apply_sheet_kept_missing(), from: "0", to: "1" }),
      m.view_stale_count({ label: m.project_view_mode(), from: "Copies", to: "Symlinks" }),
    ])
  })

  it("says only that the plan changed when no counted part differs", () => {
    expect(staleReasons(m, plan, { ...plan, basisDigest: "b" })).toEqual([m.view_stale_plan()])
  })

  it("names the entries a replacement swapped when the counts stay equal", () => {
    const entry = (name: string) => ({ path: path(`/p/View/${name}.fits`), source: { source: "light" as const, captureKey: name, assetId: name }, placement: { kind: "copy" as const }, sizeBytes: 1 })
    const reviewed = { ...plan, entries: [entry("a"), entry("b")] }
    const latest = { ...plan, basisDigest: "b", entries: [entry("a"), entry("c")] }
    expect(staleReasons(m, reviewed, latest)).toEqual([m.view_stale_count({ label: m.view_entries(), from: "/p/View/b.fits", to: "/p/View/c.fits" })])
  })

  it("names a swapped unplaced file and kept-missing file at equal counts", () => {
    const foreign = (name: string) => ({ path: path(name), evidence: undefined }) as unknown as ApplyPreview_Serialize["foreign"][number]
    const reviewed = { ...plan, foreign: [foreign("f1")], keptMissing: [path("k1")] }
    const latest = { ...plan, basisDigest: "b", foreign: [foreign("f2")], keptMissing: [path("k2")] }
    expect(staleReasons(m, reviewed, latest)).toEqual([
      m.view_stale_count({ label: m.project_apply_unplaced(), from: "f1", to: "f2" }),
      m.view_stale_count({ label: m.apply_sheet_kept_missing(), from: "k1", to: "k2" }),
    ])
  })
})

describe("frames of an added session", () => {
  const captures = [capture("a", "s1", "included"), capture("b", "s1", "excluded"), capture("c", "s1", "included")]

  it("counts only included captures, and none when the Project holds no capture of the session", () => {
    expect(includedFrames(captures)("s1")).toBe(2)
    expect(includedFrames(captures)("s2")).toBeNull()
  })

  it("counts the light entries the plan places, not the stored flags", () => {
    const entry = (captureKey: string) => ({ path: path(captureKey), source: { source: "light" as const, captureKey, assetId: captureKey }, placement: { kind: "copy" as const }, sizeBytes: 1 })
    // Capture c was marked Unusable after it was added: its flag says included but the plan leaves it out.
    expect(plannedFrames(captures, [entry("a")])("s1")).toBe(1)
    expect(plannedFrames(captures, [])("s2")).toBeNull()
  })
})
