/**
 * The Apply sheet's folder tree (PREP-AC-32, PREP-AC-33, PREP-AC-38): the
 * folders `folderTree()` builds from a preview's entries, named as the
 * backend plan names them (`crates/platevault-core/src/apply/plan.rs`).
 */
import { describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ViewPlanEntry } from "@/api/ipc"
import type { ViewFolderNode } from "@/components/domain/view-folder-tree"
import { folderTree } from "./apply-sheet"

const ROOT = "/p/NGC 7000 HOO"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const entry = (relative: string, kind: "symlink" | "copy" = "symlink"): ViewPlanEntry =>
  ({ path: path(`${ROOT}/View/${relative}`), source: { source: "light", captureKey: relative, assetId: relative }, placement: { kind }, sizeBytes: 10 }) as unknown as ViewPlanEntry
const preview = (entries: ViewPlanEntry[]): ApplyPreview_Serialize =>
  ({ projectFolder: path(ROOT), mode: "symlinks", entries }) as unknown as ApplyPreview_Serialize

const tree = (...relative: string[]) => {
  const entries = relative.map((r) => entry(r))
  return folderTree(entries, preview(entries))
}

/** Every folder's path, depth first, in the order the plan placed them. */
function paths(node: ViewFolderNode): string[] {
  return node.children.flatMap((child) => [child.path, ...paths(child)])
}
const find = (node: ViewFolderNode, target: string): ViewFolderNode | undefined => (node.path === target ? node : node.children.map((c) => find(c, target)).find(Boolean))

describe("Apply sheet folder tree", () => {
  it("two groups, two cameras: GROUP_ folders hold NIGHT_ folders and each group's calibration", () => {
    const view = tree(
      "GROUP_Esprit-100-ASI533MC/NIGHT_2026-09-20/Lights/OIII_GAIN_101_300s/l1.fits",
      "GROUP_Esprit-100-ASI533MC/NIGHT_2026-09-20/Flats/OIII_GAIN_101/f1.fits",
      "GROUP_Esprit-100-ASI533MC/Darks/GAIN_101_300s/d1.fits",
      "GROUP_Esprit-100-ASI533MC/Bias/GAIN_101/b1.fits",
      "GROUP_RedCat-51-ASI2600MM/NIGHT_2026-09-18/Lights/Ha_GAIN_100_300s/l2.fits",
      "GROUP_RedCat-51-ASI2600MM/Darks/GAIN_100_300s/d2.fits",
      "GROUP_RedCat-51-ASI2600MM/Bias/GAIN_100/b2.fits",
    )
    expect(view.children.map((c) => c.name)).toEqual(["GROUP_Esprit-100-ASI533MC", "GROUP_RedCat-51-ASI2600MM"])
    expect(paths(view)).toContain("GROUP_RedCat-51-ASI2600MM/NIGHT_2026-09-18/Lights/Ha_GAIN_100_300s")
    expect(find(view, "GROUP_Esprit-100-ASI533MC/Darks/GAIN_101_300s")?.entries).toBe(1)
  })

  it("one group: the nights and Bias/ sit right under View, with no GROUP_ folder", () => {
    const view = tree("Bias/b1.fits", "NIGHT_2026-09-02/Lights/L/l1.fits", "NIGHT_2026-09-02/Lights/L/l2.fits", "NIGHT_2026-09-02/Flats/L/f1.fits")
    expect(view.children.map((c) => c.name)).toEqual(["Bias", "NIGHT_2026-09-02"])
    expect(paths(view).some((p) => p.startsWith("GROUP_"))).toBe(false)
    expect(find(view, "NIGHT_2026-09-02/Lights/L")?.entries).toBe(2)
  })

  it("mixed gain: Darks carry GAIN_<g>_<exposure>s, Bias only GAIN_<g>", () => {
    const view = tree("Darks/GAIN_100_300s/d1.fits", "Darks/GAIN_0_300s/d2.fits", "Bias/GAIN_100/b1.fits", "Bias/GAIN_0/b2.fits")
    expect(paths(view)).toEqual(["Darks", "Darks/GAIN_100_300s", "Darks/GAIN_0_300s", "Bias", "Bias/GAIN_100", "Bias/GAIN_0"])
  })

  it("uniform gain: no GAIN_ part anywhere, frames sit in Darks/ and Bias/", () => {
    const view = tree("Darks/d1.fits", "Darks/d2.fits", "Bias/b1.fits", "NIGHT_2026-09-02/Lights/Ha/l1.fits")
    expect(paths(view).some((p) => p.includes("GAIN_"))).toBe(false)
    expect(find(view, "Darks")?.entries).toBe(2)
    expect(find(view, "Bias")?.entries).toBe(1)
  })

  it("counts copy bytes and links as 0 B", () => {
    const entries = [entry("Bias/b1.fits", "copy"), entry("Darks/d1.fits", "symlink")]
    const view = folderTree(entries, preview(entries))
    expect(find(view, "Bias")?.bytes).toBe(10)
    expect(find(view, "Darks")?.bytes).toBe(0)
  })
})
