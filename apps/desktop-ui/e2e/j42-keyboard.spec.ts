import { expect, type Page, test } from "@playwright/test"

// J42 keyboard driver (docs/journeys/J42-keyboard-first-v5, G3): sends only key events after launch and records every pointer event, so SC1 ("0 pointer events") is asserted, not assumed.
// Covers the steps the shipped app can run against a mocked host: S1, S2, S3 and S8's switch. The Project and Locations steps (S4-S7, S9-S14) need the P1/P6 fixtures and stay with the journey validator.

async function launch(page: Page, singleKey = true) {
  await page.addInitScript((single) => {
    const w = window as unknown as Record<string, unknown>
    w.isTauri = true
    w.__PLATEVAULT_PREFERENCES__ = {
      preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: single },
      fallbacks: [],
    }
    w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
    let callback = 1
    w.__TAURI_INTERNALS__ = {
      transformCallback: () => callback++,
      unregisterCallback() {},
      convertFileSrc: (x: string) => x,
      invoke: async (command: string) => {
        if (command === "plugin:event|listen") return 1
        if (command === "library_list_locations") return []
        if (command === "library_list_operations") return []
        if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
        return null
      },
    }
    const pointer: string[] = []
    w.__pointerEvents = pointer
    for (const type of ["pointerdown", "pointerup", "mousedown", "mouseup", "click"]) window.addEventListener(type, (e) => {
        // A keyboard activation (Enter or Space on a button) dispatches a click with detail 0; a pointer click has detail >= 1.
        if (type === "click" && (e as MouseEvent).detail === 0) return
        pointer.push(type)
      }, true)
  }, singleKey)
  await page.goto("/")
  await expect(page.getByRole("navigation").first()).toBeVisible()
}

const pointerEvents = (page: Page) => page.evaluate(() => (window as unknown as { __pointerEvents: string[] }).__pointerEvents)
const currentNav = (page: Page) => page.locator('nav [aria-current="page"]').first()

test.describe("J42 keyboard-first", () => {
  test("S1: ? opens the shortcuts list and Esc returns focus to where it was", async ({ page }) => {
    await launch(page)
    await page.keyboard.press("Tab")
    const before = await page.evaluate(() => document.activeElement?.outerHTML ?? "")
    await page.keyboard.press("Shift+?")
    const dialog = page.getByRole("dialog", { name: "Keyboard shortcuts" })
    await expect(dialog).toBeVisible()
    await expect(dialog.getByRole("switch", { name: "Single-key shortcuts" })).toBeVisible()
    for (const item of ["Home", "Projects", "Targets", "Sessions", "Activity", "Settings"]) await expect(dialog.getByText(`Go to ${item}`, { exact: true })).toBeVisible()
    // Negative: no go-to entry for Plan or Storage.
    await expect(dialog.getByText(/^Go to (Plan|Storage)$/)).toHaveCount(0)
    await page.keyboard.press("Escape")
    await expect(dialog).toBeHidden()
    expect(await page.evaluate(() => document.activeElement?.outerHTML ?? "")).toBe(before)
    expect(await pointerEvents(page)).toEqual([])
  })

  // Known product defect astro_plan-hyot3: the dialog lacks the "Shortcuts are off while you type in a field." line (J42/S1). test.fail() keeps the assertion and errors once the copy ships, so remove it then.
  test("S1: the shortcuts dialog says shortcuts are off while typing in a field", async ({ page }) => {
    test.fail(true, "astro_plan-hyot3")
    await launch(page)
    await page.keyboard.press("Shift+?")
    await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" }).getByText("Shortcuts are off while you type in a field.")).toBeVisible({ timeout: 1500 })
  })

  // Known gap astro_plan-2tvsi: G C Calibration is not listed because its page is not registered (J42/S1). Remove test.fail once it is.
  test("S1: the shortcuts dialog lists G C Calibration", async ({ page }) => {
    test.fail(true, "astro_plan-2tvsi")
    await launch(page)
    await page.keyboard.press("Shift+?")
    await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" }).getByText("Go to Calibration", { exact: true })).toBeVisible({ timeout: 1500 })
  })

  test("S2: G then P/S go to pages, [ toggles the sidebar, Back and Forward work from the toolbar by Tab and Enter", async ({ page }) => {
    await launch(page)
    await page.keyboard.press("g")
    await page.keyboard.press("p")
    await expect(page).toHaveURL(/\/projects(\?|$)/)
    await expect(currentNav(page)).toContainText("Projects")
    await page.keyboard.press("g")
    await page.keyboard.press("s")
    await expect(page).toHaveURL(/\/sessions(\?|$)/)
    await expect(currentNav(page)).toContainText("Sessions")

    const sidebar = page.getByRole("navigation").first()
    const width = async () => (await sidebar.boundingBox())?.width ?? 0
    const expanded = await width()
    await page.keyboard.press("[")
    await expect.poll(width).toBeLessThan(expanded)
    await page.keyboard.press("[")
    await expect.poll(width).toBe(expanded)

    // Tab until Back has focus (bounded, so a lost control fails instead of hanging).
    const tabTo = async (name: string) => {
      for (let i = 0; i < 40; i++) {
        await page.keyboard.press("Tab")
        if ((await page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.textContent ?? "")).trim() === name) return
      }
      throw new Error(`Tab never reached ${name}`)
    }
    await tabTo("Back")
    await page.keyboard.press("Enter")
    await expect(page).toHaveURL(/\/projects(\?|$)/)
    await tabTo("Forward")
    await page.keyboard.press("Enter")
    await expect(page).toHaveURL(/\/sessions(\?|$)/)
    expect(await pointerEvents(page)).toEqual([])
  })

  test("S3: / focuses the search, typing fires no shortcut, Esc clears and keeps focus", async ({ page }) => {
    await launch(page)
    await page.keyboard.press("g")
    await page.keyboard.press("s")
    await expect(page).toHaveURL(/\/sessions(\?|$)/)
    await page.keyboard.press("/")
    const search = page.getByRole("searchbox").first()
    await expect(search).toBeFocused()
    await page.keyboard.type("gp")
    await expect(search).toHaveValue("gp")
    await expect(page).toHaveURL(/\/sessions(\?|$)/) // negative: g then p did not open Projects
    await page.keyboard.press("Escape")
    await expect(search).toHaveValue("")
    await expect(search).toBeFocused()
    await page.keyboard.type("Sep")
    await expect(search).toHaveValue("Sep")
    await page.keyboard.press("Tab")
    await expect(page.getByRole("button", { name: /clear/i }).first()).toBeFocused()
    await page.keyboard.press("Enter")
    await expect(search).toHaveValue("")
    await expect(search).toBeFocused()
    expect(await pointerEvents(page)).toEqual([])
  })

  test("S8: with single-key shortcuts off, G P does nothing and Ctrl+K still opens the palette", async ({ page }) => {
    await launch(page, false)
    await page.keyboard.press("g")
    await page.keyboard.press("p")
    await expect(page).toHaveURL(/\/$/)
    await page.keyboard.press("Control+k")
    const palette = page.getByRole("dialog").first()
    await expect(palette).toBeVisible()
    await page.keyboard.press("Escape")
    await expect(palette).toBeHidden()
    expect(await pointerEvents(page)).toEqual([])
  })
})
