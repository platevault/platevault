import { expect, type Page, test } from "@playwright/test"

// Layout jsdom cannot check: a pinned table's state row spans every column, so
// its message and Retry must hold to the visible frame, at the Review list's
// smallest rows height and at both ends of the sideways scroll (PIX-FR-10).
const SESSION = "8f0c5e2a-3d1b-4c7e-9a6f-1b2c3d4e5f60"

type List = "empty" | "fails"

async function openReview(page: Page, list: List) {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.addInitScript(
    ({ session, list: kind }) => {
      const w = window as unknown as Record<string, unknown>
      w.isTauri = true
      w.__PLATEVAULT_PREFERENCES__ = {
        preferences: { theme: { mode: "fixed", theme: "platevault-light" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true },
        fallbacks: [],
      }
      // The smallest rows height: the store clamps 1 px up to the minimum.
      localStorage.setItem("platevault.review", JSON.stringify({ rowsHeightPx: 1 }))
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
      const key = "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300"
      const unresolved = { state: "unresolved" }
      let callback = 1
      w.__TAURI_INTERNALS__ = {
        transformCallback: () => callback++,
        unregisterCallback() {},
        convertFileSrc: (x: string) => x,
        invoke: async (command: string) => {
          if (command === "plugin:event|listen") return 1
          if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
          if (command === "library_session")
            return {
              detail: { summary: { session: { id: session, key, groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }, locationIds: [], assetCount: 0, captureCount: 0, availability: "available", lastObservedAt: null, provisional: false, successors: [] }, assets: [], members: [], associations: [], lineage: [] },
              targetAssessments: [],
            }
          if (command === "pix_session_intake")
            return {
              intake: { sessionId: session, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: "rig-1", reviewFinished: false, unreviewedFrames: 0, changedFrames: 0 },
              calibration: { sessionId: session, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
              health: { bias: "intact", dark: "intact", flat: "intact" },
              blockers: [{ blocker: "not_ready", readiness: "needs_review" }],
            }
          if (command === "pix_session_review_list") {
            if (kind === "fails") throw { code: "source_unavailable", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
            return { sessionId: session, groupingRevision: 4, filter: "all", counts: { all: 0, picked: 0, rejected: 0, unreviewed: 0 }, frames: [] }
          }
          if (command.startsWith("library_list") || command === "pix_list_measurement_runs") return []
          return null
        },
      }
    },
    { session: SESSION, list },
  )
  await page.goto(`/#/sessions/${SESSION}?step=review`)
}

/** Each of `names` lies inside the frame below its header, at scroll 0 and scrolled to the end. */
async function expectInView(page: Page, names: (page: Page) => ReturnType<Page["getByText"]>[]) {
  const frame = page.getByRole("region", { name: /Frames in this review/ })
  await expect(names(page)[0]!).toBeVisible()
  for (const left of [0, Number.MAX_SAFE_INTEGER]) {
    await frame.evaluate((el, x) => el.scrollTo({ left: x }), left)
    const box = await frame.boundingBox()
    const head = await frame.locator("thead").boundingBox()
    expect(box && head).toBeTruthy()
    for (const target of names(page)) {
      const r = (await target.boundingBox())!
      expect(r.x).toBeGreaterThanOrEqual(box!.x - 0.5)
      expect(r.x + r.width).toBeLessThanOrEqual(box!.x + box!.width + 0.5)
      expect(r.y).toBeGreaterThanOrEqual(head!.y + head!.height - 0.5)
      expect(r.y + r.height).toBeLessThanOrEqual(box!.y + box!.height + 0.5)
    }
  }
}

test("an empty Review list keeps No frames in view at the smallest rows height", async ({ page }) => {
  await openReview(page, "empty")
  await expectInView(page, (p) => [p.getByRole("heading", { name: "No frames" })])
})

test("a failed Review list keeps its message and Retry in view at the smallest rows height", async ({ page }) => {
  await openReview(page, "fails")
  await expectInView(page, (p) => [p.getByText("The source is unavailable. Reconnect its drive, then retry."), p.getByRole("button", { name: "Retry" })])
})
