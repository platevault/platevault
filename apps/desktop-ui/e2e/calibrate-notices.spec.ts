import { expect, test } from "@playwright/test"
import { installTauriStub } from "./support/tauri-stub"

// jsdom has no layout. A full-width notice with a margin runs past its box, so this measures the rendered Calibrate check.
const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const S2 = "44444444-4444-4444-4444-444444444444"
const G1 = "33333333-3333-3333-3333-333333333333"

test("Calibrate: the mixed dark versions notice stays inside the Calibration check box", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 })
  await installTauriStub(page, {
    theme: "platevault-light",
    data: { P, S1, S2, G1 },
    handlers: ({ P, S1, S2, G1 }) => {
      const path = (d: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(d)], display: d })
      const summary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
      const inputs = {
        desired: {
          projectId: P,
          revision: 4,
          lifecycle: "open",
          settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") },
          groups: [{ id: G1, rigId: "rig", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0 }],
          sessions: [S1, S2].map((sessionId) => ({ sessionId, groupId: G1, placement: "framing", targetId: "t", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } })),
          captures: [
            { captureKey: "c1", sessionId: S1, copies: [], inclusion: { state: "included", basis: "default" }, qualityWhenAdded: "unknown" },
            { captureKey: "c2", sessionId: S2, copies: [], inclusion: { state: "included", basis: "default" }, qualityWhenAdded: "unknown" },
          ],
        },
        keywords: { group: "GROUP", panel: "PANEL" },
        folders: [],
        pending: [],
        suggestions: [],
        panels: [],
        panelOffers: [],
        heldFrames: [],
      }
      const entries = [
        { path: path("/p/Cygnus HOO/View/NIGHT_2026-09-18/Lights/Ha/a.fits"), source: { source: "light", captureKey: "c1", assetId: "a1" }, placement: { kind: "symlink" }, sizeBytes: 10 },
        { path: path("/p/Cygnus HOO/View/NIGHT_2026-09-19/Lights/OIII/b.fits"), source: { source: "light", captureKey: "c2", assetId: "a2" }, placement: { kind: "symlink" }, sizeBytes: 10 },
      ]
      const preview = { projectId: P, desiredRevision: 4, appliedGeneration: 1, basisDigest: "d", projectFolder: path("/p/Cygnus HOO"), mode: "symlinks", entries, footprint: { frames: 2, bytes: 20, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: { [S1]: "dark", [S2]: "dark" }, blockers: [] }
      const pin = (revision: number) => ({ state: "pinned", origin: "automatic", target: { captured: "2026-09-16T21:00:00Z", files: [], evaluation: { verdict: "compatible", criteria: [], evidence: [] }, input: { form: "master", masterId: "mst", revision } } })
      // Two dark versions across the two light sets: the notice shows.
      const admission = (sessionId: string, revision: number) => ({ intake: {}, calibration: { sessionId, generation: 1, matchingPending: false, dark: pin(revision), flat: { state: "unresolved" }, bias: { state: "declined", origin: "camera_default" } }, health: { dark: "intact", flat: "intact", bias: "intact" }, offline: [], blockers: [] })
      return (command, args) => {
          if (["library_list_locations", "library_list_operations", "project_previous_items", "prepare_profiles"].includes(command)) return []
          if (command === "project_list") return [summary]
          if (command === "project_inputs") return inputs
          if (command === "project_progress") return { projectId: P, revision: 4, goals: [], warnings: [] }
          if (command === "project_apply_preview") return preview
          if (command === "pix_session_intake") return admission(args!.sessionId!, args!.sessionId === S1 ? 3 : 4)
        return undefined
      }
    },
  })
  await page.goto(`/#/projects/${P}?stage=calibrate`)
  const darks = page.locator("[data-mixed-darks]")
  await expect(darks).toBeVisible()
  const fits = await darks.evaluate((el) => {
    const parent = el.parentElement!
    return { right: el.getBoundingClientRect().right, parentRight: parent.getBoundingClientRect().right, overflow: parent.scrollWidth - parent.clientWidth }
  })
  expect(fits.right).toBeLessThanOrEqual(fits.parentRight + 0.5)
  expect(fits.overflow).toBeLessThanOrEqual(0)
})
