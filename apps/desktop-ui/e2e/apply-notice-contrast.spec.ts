import { createRequire } from "node:module"
import { expect, test } from "@playwright/test"

// jsdom computes no colour. The Developer Mode notice's buttons sit in its muted description and must keep their own text colour (WCAG 1.4.3).
const axe = createRequire(import.meta.url).resolve("axe-core/axe.min.js")
const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const S2 = "44444444-4444-4444-4444-444444444444"
const G1 = "33333333-3333-3333-3333-333333333333"

test("Apply sheet, dark: the Developer Mode notice's buttons meet 4.5:1 text contrast", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 })
  await page.addInitScript(
    ({ P, S1, S2, G1 }) => {
      const w = window as unknown as Record<string, unknown>
      const path = (d: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(d)], display: d })
      const summary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
      const inputs = {
        desired: {
          projectId: P,
          revision: 4,
          lifecycle: "open",
          settings: { mode: "symlinks", keywords: null, profileId: "55555555-5555-5555-5555-555555555555", parent: path("/p") },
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
      const preview = { projectId: P, desiredRevision: 4, appliedGeneration: 1, basisDigest: "d", projectFolder: path("/p/Cygnus HOO"), mode: "symlinks", entries, footprint: { frames: 2, bytes: 20, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: { [S1]: "dark", [S2]: "dark" }, blockers: [{ blocker: "symlinks_unavailable" }] }
      const pin = (revision: number) => ({ state: "pinned", origin: "automatic", target: { captured: "2026-09-16T21:00:00Z", files: [], evaluation: { verdict: "compatible", criteria: [], evidence: [] }, input: { form: "master", masterId: "mst", revision } } })
      const admission = (sessionId: string, revision: number) => ({ intake: {}, calibration: { sessionId, generation: 1, matchingPending: false, dark: pin(revision), flat: { state: "unresolved" }, bias: { state: "declined", origin: "camera_default" } }, health: { dark: "intact", flat: "intact", bias: "intact" }, blockers: [] })
      w.isTauri = true
      w.__PLATEVAULT_PREFERENCES__ = { preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true }, fallbacks: [] }
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
      let callback = 1
      w.__TAURI_INTERNALS__ = {
        transformCallback: () => callback++,
        unregisterCallback() {},
        convertFileSrc: (x: string) => x,
        invoke: async (command: string, args?: { sessionId?: string }) => {
          if (command === "plugin:event|listen") return 1
          if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
          if (["library_list_locations", "library_list_operations", "project_previous_items"].includes(command)) return []
          if (command === "prepare_profiles") return [{ id: "55555555-5555-5555-5555-555555555555", name: "Tool", kind: "generic", executable: path("/usr/bin/tool"), args: [], correctionRoute: "patched_copies", capabilityEvidence: { inputBehavior: "read_only" }, revision: 1, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z" }]
          if (command === "project_list") return [summary]
          if (command === "project_inputs") return inputs
          if (command === "project_progress") return { projectId: P, revision: 4, goals: [], warnings: [] }
          if (command === "project_apply_preview") return preview
          if (command === "pix_session_intake") return admission(args!.sessionId!, args!.sessionId === S1 ? 3 : 4)
          return null
        },
      }
    },
    { P, S1, S2, G1 },
  )
  await page.goto(`/#/projects/${P}?stage=view&apply=open`)
  const notice = page.getByRole("dialog").getByRole("status").filter({ has: page.getByRole("button", { name: "Check again" }) })
  await expect(notice).toBeVisible()
  await page.addScriptTag({ path: axe })
  const failing = await page.evaluate(async () => {
    const run = (window as unknown as { axe: { run: (c: unknown, o: unknown) => Promise<{ violations: { nodes: { target: string[] }[] }[] }> } }).axe.run
    const result = await run({ include: [["[role=dialog] [role=status]"]] }, { runOnly: ["color-contrast"] })
    return result.violations.flatMap((v) => v.nodes.map((n) => n.target.join(" ")))
  })
  expect(failing).toEqual([])
})
