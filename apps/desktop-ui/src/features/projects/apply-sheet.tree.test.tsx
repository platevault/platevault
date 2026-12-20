/**
 * The Apply sheet's folder tree (PREP-AC-32, PREP-AC-33, PREP-AC-38): the
 * sheet is rendered from a preview and the visible treeitems are asserted,
 * named as the backend plan names them (`crates/platevault-core/src/apply/plan.rs`).
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectSummary, ViewPlanEntry } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { ApplySheet, folderTree } from "./apply-sheet"
import { nativeWire } from "@/lib/native-path"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const ROOT = "/p/NGC 7000 HOO"
const HEADER: ProjectSummary = { id: PROJECT, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const entry = (relative: string, kind: "symlink" | "copy" = "symlink"): ViewPlanEntry =>
  ({ path: path(relative), source: { source: "light", captureKey: relative, assetId: relative }, placement: { kind }, sizeBytes: 10 }) as unknown as ViewPlanEntry

/** Renders the sheet for a preview made of `relative` paths (`ViewPlanEntry.path` is relative to `View/`, as the planner sends it); returns the tree's visible folder paths. */
async function shown(relative: string[], kind: "symlink" | "copy" = "symlink", root = ROOT): Promise<string[]> {
  const sheet = {
    projectId: PROJECT,
    desiredRevision: 4,
    appliedGeneration: 1,
    basisDigest: "digest-a",
    projectFolder: path(root),
    mode: kind === "symlink" ? "symlinks" : "copies",
    entries: relative.map((r) => entry(r, kind)),
    footprint: { frames: relative.length, bytes: 0, cloned: 0, linked: 0 },
    excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 },
    freeBytes: null,
    freeUnreadable: false,
    foreign: [],
    changedCopies: [],
    leftovers: [],
    darkKeys: {},
    blockers: [],
  } as unknown as ApplyPreview_Serialize
  mockIPC((command) => (command === "project_apply_preview" ? sheet : null))
  render(
    <QueryClientProvider client={createQueryClient()}>
      <ApplySheet header={HEADER} onClose={() => undefined} />
    </QueryClientProvider>,
  )
  await screen.findByRole("tree", { name: m.view_tree_of({ name: HEADER.name }) })
  return screen.getAllByRole("treeitem").map((el) => readable(el.dataset.path ?? ""))
}

/** A folder's identity (its components' native keys, joined by `/`) as the UTF-8 relative path it names. */
const readable = (key: string) =>
  key === "" ? "" : key.split("/").map((part) => new TextDecoder().decode(new Uint8Array(part.slice(part.indexOf(":") + 1).split(",").map(Number)))).join("/")

const item = (folder: string) => screen.getAllByRole("treeitem").find((el) => readable(el.dataset.path ?? "") === folder)

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

describe("Apply sheet folder tree", () => {
  it("two groups, two cameras: GROUP_ folders hold NIGHT_ folders and each group's calibration", async () => {
    const folders = await shown([
      "GROUP_Esprit-100-ASI533MC/NIGHT_2026-09-20/Lights/OIII_GAIN_101_300s/l1.fits",
      "GROUP_Esprit-100-ASI533MC/NIGHT_2026-09-20/Flats/OIII_GAIN_101/f1.fits",
      "GROUP_Esprit-100-ASI533MC/Darks/GAIN_101_300s/d1.fits",
      "GROUP_Esprit-100-ASI533MC/Bias/GAIN_101/b1.fits",
      "GROUP_RedCat-51-ASI2600MM/NIGHT_2026-09-18/Lights/Ha_GAIN_100_300s/l2.fits",
      "GROUP_RedCat-51-ASI2600MM/Darks/GAIN_100_300s/d2.fits",
      "GROUP_RedCat-51-ASI2600MM/Bias/GAIN_100/b2.fits",
    ])
    expect(folders.filter((p) => p && !p.includes("/"))).toEqual(["GROUP_Esprit-100-ASI533MC", "GROUP_RedCat-51-ASI2600MM"])
    // The Esprit lights, flats and dark share one gain.
    expect(folders).toContain("GROUP_Esprit-100-ASI533MC/NIGHT_2026-09-20/Lights/OIII_GAIN_101_300s")
    expect(folders).toContain("GROUP_Esprit-100-ASI533MC/NIGHT_2026-09-20/Flats/OIII_GAIN_101")
    expect(folders).toContain("GROUP_Esprit-100-ASI533MC/Darks/GAIN_101_300s")
    expect(folders).toContain("GROUP_RedCat-51-ASI2600MM/NIGHT_2026-09-18/Lights/Ha_GAIN_100_300s")
    expect(item("GROUP_Esprit-100-ASI533MC/Darks/GAIN_101_300s")).toHaveTextContent(m.view_tree_links({ count: 1 }))
  })

  it("one group: the nights and Bias/ sit right under View, with no GROUP_ folder", async () => {
    const folders = await shown(["Bias/b1.fits", "NIGHT_2026-09-02/Lights/L/l1.fits", "NIGHT_2026-09-02/Lights/L/l2.fits", "NIGHT_2026-09-02/Flats/L/f1.fits"])
    expect(folders.filter((p) => p && !p.includes("/"))).toEqual(["Bias", "NIGHT_2026-09-02"])
    expect(folders.some((p) => p.startsWith("GROUP_"))).toBe(false)
    expect(item("NIGHT_2026-09-02/Lights/L")).toHaveTextContent(m.view_tree_links({ count: 2 }))
  })

  it("mixed gain: lights and flats of both nights, Darks and Bias carry the gain, no folder holds OFFSET_", async () => {
    const folders = await shown([
      "NIGHT_2026-09-18/Lights/Ha_GAIN_100_300s/l1.fits",
      "NIGHT_2026-09-18/Flats/Ha_GAIN_100/f1.fits",
      "NIGHT_2026-09-20/Lights/Ha_GAIN_0_300s/l2.fits",
      "NIGHT_2026-09-20/Flats/Ha_GAIN_0/f2.fits",
      "Darks/GAIN_100_300s/d1.fits",
      "Darks/GAIN_0_300s/d2.fits",
      "Bias/GAIN_100/b1.fits",
      "Bias/GAIN_0/b2.fits",
    ])
    expect(folders).toHaveLength(17)
    expect(folders.some((p) => p.includes("OFFSET_"))).toBe(false)
    expect(folders).toEqual(
      expect.arrayContaining([
        "NIGHT_2026-09-18/Lights/Ha_GAIN_100_300s",
        "NIGHT_2026-09-18/Flats/Ha_GAIN_100",
        "NIGHT_2026-09-20/Lights/Ha_GAIN_0_300s",
        "NIGHT_2026-09-20/Flats/Ha_GAIN_0",
        "Darks/GAIN_100_300s",
        "Darks/GAIN_0_300s",
        "Bias/GAIN_100",
        "Bias/GAIN_0",
      ]),
    )
  })

  it("uniform gain: no GAIN_ part anywhere, lights sit in Lights/Ha_300s/, frames in Darks/ and Bias/", async () => {
    const folders = await shown(["Darks/d1.fits", "Darks/d2.fits", "Bias/b1.fits", "NIGHT_2026-09-02/Lights/Ha_300s/l1.fits", "NIGHT_2026-09-02/Flats/Ha/f1.fits"])
    expect(folders.some((p) => p.includes("GAIN_") || p.includes("OFFSET_"))).toBe(false)
    expect(folders).toContain("NIGHT_2026-09-02/Lights/Ha_300s")
    expect(item("Darks")).toHaveTextContent(m.view_tree_links({ count: 2 }))
    expect(item("Bias")).toHaveTextContent(m.view_tree_links({ count: 1 }))
  })

  it("counts copy bytes and links as 0 B", async () => {
    const folders = await shown(["Bias/b1.fits", "Darks/d1.fits"], "copy")
    expect(folders).toEqual(expect.arrayContaining(["Bias", "Darks"]))
    expect(item("Bias")).toHaveTextContent(m.wrapup_copies({ count: 1 }))
  })

  it("keeps every real folder of a relative entry, whatever the Project folder is named", async () => {
    const folders = await shown(["Darks/GAIN_100_300s/cal-70.fits", "View/l1.fits"], "symlink", "/Darks")
    expect(folders.filter((p) => p && !p.includes("/"))).toEqual(["Darks", "View"])
    expect(folders).toContain("Darks/GAIN_100_300s")
    expect(item("View")).toHaveTextContent(m.view_tree_links({ count: 1 }))
  })
})

describe("folderTree splits native components", () => {
  const bytes = (text: string) => [...new TextEncoder().encode(text)]
  const rawEntry = (payload: number[]): ViewPlanEntry =>
    ({ path: nativeWire("unix-bytes", payload), source: { source: "light", captureKey: payload.join(","), assetId: "a" }, placement: { kind: "copy" }, sizeBytes: 10 }) as unknown as ViewPlanEntry

  it("keeps a byte FE folder and a literal `\\xFE` folder apart, one entry each", () => {
    const tree = folderTree([rawEntry([0xfe, ...bytes("/light.fits")]), rawEntry(bytes("\\xFE/light.fits"))])
    expect(tree.children.map((c) => [c.name, c.entries])).toEqual([
      ["\\xFE", 1],
      ["\\\\xFE", 1],
    ])
    expect(new Set(tree.children.map((c) => c.path)).size).toBe(2)
  })

  it("keeps distinct native folders distinct (seeded property)", () => {
    const alphabet = [0x5c, 0x78, 0x46, 0x45, 0xfe, 0xff, 0xef, 0xbb, 0xbf, 0x61, 0x2e, 0x75, 0x7b, 0x7d]
    let seed = 2396
    const random = () => ((seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) / 4294967296)
    for (let round = 0; round < 300; round++) {
      const names = new Map<string, number[]>()
      for (let i = 0; i < 6; i++) {
        const name = Array.from({ length: 1 + Math.floor(random() * 4) }, () => alphabet[Math.floor(random() * alphabet.length)]!)
        if (name.length === 1 && name[0] === 0x2e) continue
        names.set(name.join(","), name)
      }
      const tree = folderTree([...names.values()].map((name) => rawEntry([...name, ...bytes("/f.fits")])))
      expect(tree.children).toHaveLength(names.size)
      expect(new Set(tree.children.map((c) => c.name)).size).toBe(names.size)
      expect(tree.children.every((c) => c.entries === 1)).toBe(true)
    }
  })
})
