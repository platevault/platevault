import { expect, type Page, test } from "@playwright/test"
import { candidate, row, targetsPage } from "../src/features/targets/__fixtures__/targets-host"

// A row graded in all seven bands: the Filters strip is wider than its column, so it clips at the end.
const BANDS = ["L", "R", "G", "B", "Ha", "SII", "OIII"] as const
const GRADES = ["good", "good", "good", "good", "marginal", "marginal", "poor"] as const
const PAGE = targetsPage([
  row(candidate("t-m31", "M 31"), { bands: BANDS.map((band, i) => ({ band, grade: GRADES[i]!, clearMinutes: 120 - 10 * i })) }),
])
const curve = (distanceDeg: number, widthDays: number) => ({ distanceDeg, widthDays })
const MOON = { L: curve(120, 14), R: curve(120, 14), G: curve(120, 14), B: curve(120, 14), Ha: curve(60, 7), SII: curve(60, 7), OIII: curve(50, 7) }

const LOCALES = [
  { language: "en-GB", trigger: "Why this guidance" },
  { language: "pt-BR", trigger: "Por que esta orientação" },
] as const

/** The Targets list on the production route with mocked IPC, at the given window width and language. */
async function openTargets(page: Page, width: number, language: string) {
  await page.setViewportSize({ width, height: 800 })
  await page.addInitScript(
    ({ targets, moon, lang }) => {
      const w = window as unknown as Record<string, unknown>
      w.isTauri = true
      w.__PLATEVAULT_PREFERENCES__ = {
        preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: lang, singleKeyShortcuts: true, automaticUpdateChecks: true, releaseCandidates: false },
        fallbacks: [],
      }
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
      let callback = 1
      const site = { id: "site-1", name: "Backyard", revision: 2, latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: 10, obstructionFloorDeg: 0, timeZone: "Europe/Amsterdam", createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
      w.__TAURI_INTERNALS__ = {
        transformCallback: () => callback++,
        unregisterCallback() {},
        convertFileSrc: (x: string) => x,
        invoke: async (command: string) => {
          if (command === "plugin:event|listen") return 1
          if (command === "planning_target_rows") return targets
          if (command === "planning_library_criteria") return { revision: 1, criteria: { minAltitudeDeg: 30, darkness: "astronomical", minDurationMinutes: 60, moon } }
          if (command === "planning_home_criteria") return { criteria: targets.storedCriteria, revision: 3 }
          if (command === "planning_list_sites") return { sites: [site], defaultSiteId: site.id, settingsRevision: 5 }
          if (command === "targets_presets_list") return { builtin: [{ preset: "best_tonight_broadband" }], saved: [] }
          if (command === "library_list_equipment" || command === "library_list_locations" || command === "planning_target_gaps") return []
          if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
          return null
        },
      }
    },
    { targets: PAGE, moon: MOON, lang: language },
  )
  await page.goto("/#/targets")
  await expect(page.getByRole("table").locator("tbody td").first()).toBeVisible({ timeout: 20_000 })
}

// 1280 is the width where the pinned Actions column leaves the least room; 1920 is the roomy one.
for (const { language, trigger: triggerName } of LOCALES) {
  for (const width of [1280, 1920]) {
    test(`Targets row at ${width} px in ${language} with seven bands: Why this guidance is inside its cell, in view and under the pointer`, async ({ page }) => {
      await openTargets(page, width, language)
      const trigger = page.getByRole("table").getByRole("button", { name: triggerName })
      await expect(trigger).toBeVisible()

      const box = await trigger.evaluate((el) => {
        const r = el.getBoundingClientRect()
        const cell = el.closest("td")!.getBoundingClientRect()
        const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)
        return { left: r.left, right: r.right, cellLeft: cell.left, cellRight: cell.right, windowWidth: window.innerWidth, onTop: hit === el || el.contains(hit) }
      })
      expect(box.left).toBeGreaterThanOrEqual(box.cellLeft - 0.5)
      expect(box.right).toBeLessThanOrEqual(box.cellRight + 0.5)
      expect(box.left).toBeGreaterThanOrEqual(0)
      expect(box.right).toBeLessThanOrEqual(box.windowWidth)
      expect(box.onTop).toBe(true)

      // A real pointer click opens it.
      await trigger.click()
      await expect(page.locator("dl").getByText("OIII", { exact: true })).toBeVisible()
    })

    test(`Targets row at ${width} px in ${language} with seven bands: every column header stays in view and under its own pointer target`, async ({ page }) => {
      await openTargets(page, width, language)
      // The pinned Actions header (last) covers what lies under it: judge each other header by the part of it left of Actions and inside the window.
      const headers = await page.getByRole("table").locator("thead th").evaluateAll((ths) => {
        const actionsLeft = ths[ths.length - 1]!.getBoundingClientRect().left
        return ths.slice(0, -1).map((th) => {
          const r = th.getBoundingClientRect()
          const left = Math.max(r.left, 0)
          const right = Math.min(r.right, actionsLeft, window.innerWidth)
          const x = (left + right) / 2
          const hit = document.elementFromPoint(x, r.top + r.height / 2)
          return { name: th.textContent?.trim() ?? "", visibleWidth: right - left, own: hit !== null && th.contains(hit) }
        })
      })
      expect(headers.length).toBeGreaterThan(5)
      expect(headers.filter((h) => h.visibleWidth < 24 || !h.own)).toEqual([])
    })
  }
}
