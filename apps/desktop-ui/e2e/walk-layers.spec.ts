import { expect, type Page, test } from "@playwright/test"

// jsdom has no hit testing. These click for real, so a layer that intercepts the pointer fails the test; nothing is forced.
async function launch(page: Page, scheme: "light" | "dark") {
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.emulateMedia({ colorScheme: scheme })
  await page.addInitScript((theme) => {
    const w = window as unknown as Record<string, unknown>
    w.isTauri = true
    w.__PLATEVAULT_PREFERENCES__ = {
      preferences: { theme: { mode: "fixed", theme }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true, automaticUpdateChecks: true, releaseCandidates: false },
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
  }, `platevault-${scheme}`)
  await page.goto("/#/settings/help")
  await page.getByRole("button", { name: "Restart walk" }).click()
  await expect(page.locator("[data-coach-walk]")).toBeVisible()
  await expect(page.locator("html")).toHaveAttribute("data-theme", `platevault-${scheme}`)
}

// Raises a toast with an Undo action and clicks it with the mouse: whatever sits over the toast takes the click and the test fails.
async function undoToastTakesTheClick(page: Page) {
  await page.evaluate(async () => {
    // The app's own module instance: the dev server may tag the URL, and a second import would add to a manager nothing shows.
    const url = performance.getEntriesByType("resource").map((e) => e.name).find((n) => n.includes("/components/ui/toast.tsx"))
    const toast = await import(/* @vite-ignore */ url ?? "/src/components/ui/toast.tsx")
    ;(window as unknown as { __undone: boolean }).__undone = false
    toast.showToast({ title: "Archived", action: { label: "Undo", onClick: () => ((window as unknown as { __undone: boolean }).__undone = true) } })
  })
  await page.getByRole("button", { name: "Undo" }).click()
  expect(await page.evaluate(() => (window as unknown as { __undone: boolean }).__undone)).toBe(true)
}

const stop = (page: Page) => page.locator("[data-coach-walk]").getAttribute("data-coach-walk")

for (const scheme of ["light", "dark"] as const) {
  test(`mouse Back and Next work over the open Import sheet (${scheme})`, async ({ page }) => {
    await launch(page, scheme)
    for (let i = 0; i < 12 && (await stop(page)) !== "/import"; i++) await page.locator("[data-coach-next]").click()
    expect(await stop(page)).toBe("/import")
    await expect(page.locator("[role=dialog]:not([data-coach-mark])").first()).toBeVisible()
    await page.locator("[data-coach-back]").click()
    expect(await stop(page)).not.toBe("/import")
    await page.locator("[data-coach-next]").click()
    expect(await stop(page)).toBe("/import")
    await page.locator("[data-coach-next]").click()
    expect(await stop(page)).not.toBe("/import")
  })

  test(`the Import stop blocks the sheet behind it and keeps focus in the walk (${scheme})`, async ({ page }) => {
    await launch(page, scheme)
    for (let i = 0; i < 12 && (await stop(page)) !== "/import"; i++) await page.locator("[data-coach-next]").click()
    expect(await stop(page)).toBe("/import")
    // A real click on the sheet's Source button, which sits behind the scrim, must do nothing.
    const source = page.getByRole("button", { name: /source/i }).first()
    const at = await source.boundingBox()
    expect(at).not.toBeNull()
    await page.mouse.click(at!.x + at!.width / 2, at!.y + at!.height / 2)
    await expect(source).not.toBeFocused()
    expect(await page.evaluate(() => !!document.activeElement?.closest("[data-coach-mark]"))).toBe(true)
    for (let i = 0; i < 6; i++) {
      await page.keyboard.press("Tab")
      expect(await page.evaluate(() => !!document.activeElement?.closest("[data-coach-mark]"))).toBe(true)
    }
    expect(await stop(page)).toBe("/import")
  })

  test(`an Undo toast takes the click at the Projects stop (${scheme})`, async ({ page }) => {
    await launch(page, scheme)
    expect(await stop(page)).toBe("/projects")
    await undoToastTakesTheClick(page)
  })
}
