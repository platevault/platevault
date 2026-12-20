import { expect, type Page, test } from "@playwright/test"

// J42 keyboard driver (docs/journeys/J42-keyboard-first-v5, G3): sends only key events after launch and records every pointer event, so SC1 ("0 pointer events") is asserted, not assumed.
// Covers the steps the shipped app can run against a mocked host: S1, S2, S3, S6 and S8's switch. The Project and Locations steps (S4, S5, S7, S9-S14) need the P1/P6 fixtures and stay with the journey validator.

async function launch(page: Page, singleKey = true, sessionRows = 0) {
  await page.addInitScript(([single, sessionRows]) => {
    const w = window as unknown as Record<string, unknown>
    w.isTauri = true
    w.__PLATEVAULT_PREFERENCES__ = {
      preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: single, automaticUpdateChecks: true, releaseCandidates: false },
      fallbacks: [],
    }
    w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
    let callback = 1
    w.__TAURI_INTERNALS__ = {
      transformCallback: () => callback++,
      unregisterCallback() {},
      convertFileSrc: (x: string) => x,
      invoke: async (command: string) => {
        ;((w.__invoked ??= []) as string[]).push(command)
        if (command === "plugin:event|listen") return 1
        if (command === "library_list_locations") return []
        if (command === "library_list_operations") return []
        if (command === "library_sessions_browse") {
          const rows = Array.from({ length: sessionRows as number }, (_, i) => ({
            session: { id: `00000000-0000-0000-0000-${String(i).padStart(12, "0")}`, key: `capture-v1|type=light|night=2026-09-${String((i % 28) + 1).padStart(2, "0")}@date-loc-noon|filter=Ha|exposure_s=300`, groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: "date-loc-noon", name: null, notes: null },
            locationIds: [], assetCount: 1, captureCount: 1, availability: "available", lastObservedAt: null, provisional: false, successors: [], rig: null,
          }))
          const status = { all: rows.length, needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }
          return { rows, total: rows.length, groups: [], facets: { status, rig: [], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } }, next: null }
        }
        if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
        return null
      },
    }
    const pointer: string[] = []
    w.__pointerEvents = pointer
    // Derived from the page's own on<type> handlers, so no Pointer or Mouse event type is missed
    // (pointerrawupdate, gotpointercapture, lostpointercapture, wheel, ...).
    const types = Object.getOwnPropertyNames(window)
      .filter((k) => k.startsWith("on"))
      .map((k) => k.slice(2))
      .filter((t) => /^(pointer|mouse|gotpointercapture$|lostpointercapture$)/.test(t) || ["click", "dblclick", "auxclick", "contextmenu", "wheel"].includes(t))
    w.__recordedTypes = types
    for (const type of types) window.addEventListener(type, (e) => {
        // A keyboard activation (Enter or Space on a button) dispatches a click with detail 0; a pointer click has detail >= 1.
        if (type === "click" && (e as MouseEvent).detail === 0) return
        // Shift+F10 and the Menu key dispatch a contextmenu with button 0; a pointer right-click has button 2.
        if (type === "contextmenu" && (e as MouseEvent).button === 0) return
        pointer.push(type)
      }, true)
  }, [singleKey, sessionRows] as const)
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

  test("S1: the shortcuts dialog lists G C Calibration", async ({ page }) => {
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

  test("S3a: Tab lands on the current row, arrows and Home/End move it, Space selects, Shift+F10 opens the row menu and Esc returns", async ({ page }) => {
    await launch(page, true, 30)
    await page.keyboard.press("g")
    await page.keyboard.press("s")
    await expect(page).toHaveURL(/\/sessions(\?|$)/)
    const rows = page.getByRole("row")
    await expect(rows.nth(2)).toBeVisible()
    const dataRows = page.locator("tbody tr")
    const current = () => page.evaluate(() => Array.from(document.querySelectorAll("tbody tr")).indexOf(document.activeElement as Element))
    let reached = false
    for (let i = 0; i < 40 && !reached; i++) {
      await page.keyboard.press("Tab")
      reached = (await current()) >= 0
    }
    expect(reached, "Tab reaches a row").toBe(true)
    expect(await current()).toBe(0)
    await page.keyboard.press("ArrowDown")
    await page.keyboard.press("ArrowDown")
    expect(await current()).toBe(2)
    await page.keyboard.press("End")
    expect(await current()).toBe((await dataRows.count()) - 1)
    await page.keyboard.press("Home")
    expect(await current()).toBe(0)
    // Negative: movement selects nothing and the table keeps native semantics.
    const batchBar = page.getByLabel("Selection")
    await expect(batchBar).toHaveCount(0)
    await expect(page.locator('[role="grid"]')).toHaveCount(0)
    await page.keyboard.press("Space")
    await expect(batchBar.getByText("1 selected")).toBeVisible()
    await page.keyboard.press("Space")
    await expect(batchBar).toHaveCount(0)
    await page.keyboard.press("Shift+F10")
    await expect(page.getByRole("menu")).toBeVisible()
    await page.keyboard.press("Escape")
    await expect(page.getByRole("menu")).toBeHidden()
    expect(await current()).toBe(0)
    expect(await pointerEvents(page)).toEqual([])
  })

  test("S6: Enter on the toolbar's Import opens the sheet, Esc closes it and returns focus to the button", async ({ page }) => {
    await launch(page)
    await page.keyboard.press("g")
    await page.keyboard.press("s")
    await expect(page).toHaveURL(/\/sessions(\?|$)/)
    const importButton = page.getByRole("button", { name: /^Import/ }).first()
    let reached = false
    for (let i = 0; i < 40 && !reached; i++) {
      await page.keyboard.press("Tab")
      reached = await importButton.evaluate((el) => el === document.activeElement)
    }
    expect(reached, "Tab reaches Import").toBe(true)
    await page.keyboard.press("Enter")
    await expect(page).toHaveURL(/sheet=import/)
    const sheet = page.getByRole("dialog")
    await expect(sheet).toBeVisible()
    expect(await sheet.evaluate((el) => el.contains(document.activeElement))).toBe(true)
    await page.keyboard.press("Escape")
    await expect(sheet).toBeHidden()
    await expect(page).toHaveURL(/\/sessions(\?|$)/)
    await expect(importButton).toBeFocused()
    // Negative: opening and closing the sheet starts no import.
    expect(await page.evaluate(() => ((window as unknown as { __invoked: string[] }).__invoked ?? []).filter((c) => /^library_(start_|apply|import|ingest|run)/.test(c)))).toEqual([])
    expect(await pointerEvents(page)).toEqual([])
  })

  // Self-test of the zero-pointer-event check: a mouse move alone must be recorded.
  test("the pointer recorder catches a mouse move", async ({ page }) => {
    await launch(page)
    await page.mouse.move(200, 200)
    await page.mouse.move(240, 260)
    expect(await pointerEvents(page)).toContain("mousemove")
  })

  // Each type must be recorded: a synthetic event of that type must land in the recorder, so dropping one from the derived list fails here.
  test("the pointer recorder covers every Pointer and Mouse event type", async ({ page }) => {
    await launch(page)
    const required = ["pointerover", "pointerenter", "pointerdown", "pointermove", "pointerup", "pointercancel", "pointerout", "pointerleave", "pointerrawupdate", "gotpointercapture", "lostpointercapture", "mouseover", "mouseenter", "mousedown", "mousemove", "mouseup", "mouseout", "mouseleave", "click", "dblclick", "auxclick", "contextmenu", "wheel"]
    for (const type of required) {
      await page.evaluate((t) => document.body.dispatchEvent(new Event(t, { bubbles: true })), type)
      expect(await pointerEvents(page), `records ${type}`).toContain(type)
    }
  })

  test("S8: the switch turns single-key shortcuts off by keyboard, G P does nothing, Ctrl+K still works, and it turns back on", async ({ page }) => {
    await launch(page)
    const dialog = page.getByRole("dialog", { name: "Keyboard shortcuts" })
    // Tab (bounded) to the switch inside `scope`, press Space, and assert it flipped to `expected`.
    const flip = async (scope: ReturnType<Page["locator"]>, expected: "true" | "false") => {
      const sw = scope.getByRole("switch", { name: "Single-key shortcuts" })
      let reached = false
      await expect(sw).toBeVisible()
      for (let i = 0; i < 60 && !reached; i++) {
        await page.keyboard.press("Tab")
        reached = await sw.evaluate((el) => el === document.activeElement)
      }
      expect(reached, "Tab reaches the switch").toBe(true)
      await page.keyboard.press("Space")
      await expect(sw).toHaveAttribute("aria-checked", expected)
    }
    await page.keyboard.press("Shift+?")
    await expect(dialog).toBeVisible()
    await flip(dialog, "false")
    await page.keyboard.press("Escape")
    await expect(dialog).toBeHidden()
    await page.keyboard.press("g")
    await page.keyboard.press("p")
    await expect(page).toHaveURL(/\/$/)
    // The palette still opens; use it to reach the switch on Settings > Appearance and turn it back on.
    await page.keyboard.press("Control+k")
    const palette = page.getByRole("dialog").first()
    await expect(palette).toBeVisible()
    await page.keyboard.press("Escape")
    await expect(palette).toBeHidden()
    await page.keyboard.press("Control+k")
    await page.keyboard.type("Appearance")
    await page.keyboard.press("Enter")
    await expect(page).toHaveURL(/\/settings/)
    // Tab only after the palette is gone and the route has taken focus (shell.tsx useRouteFocus: rAF, then CLOSE_TRANSITION_MS). Earlier, the Tab budget burns inside the closing palette and the start point moves under the loop.
    await expect(page.getByRole("dialog")).toHaveCount(0)
    await expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeFocused()
    await flip(page.locator("main"), "true")
    await page.keyboard.press("g")
    await page.keyboard.press("p")
    await expect(page).toHaveURL(/\/projects(\?|$)/)
    expect(await pointerEvents(page)).toEqual([])
  })
})
