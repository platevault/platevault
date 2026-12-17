import { expect, type Page, test } from "@playwright/test"

// astro_plan-kcukp (J16 S6, WCAG 2.4.3): Tab and Shift+Tab stay inside an open dialog or the command palette.

async function launch(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>
    w.isTauri = true
    w.__PLATEVAULT_PREFERENCES__ = {
      preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true },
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
  })
  await page.goto("/")
  await expect(page.getByRole("navigation").first()).toBeVisible()
}

/** Press `key` `count` times; return a description of every focus stop outside the dialog. */
async function escapes(page: Page, key: string, count: number): Promise<string[]> {
  const out: string[] = []
  for (let i = 0; i < count; i++) {
    await page.keyboard.press(key)
    const outside = await page.evaluate(() => {
      const el = document.activeElement
      return el && !el.closest('[role="dialog"]') ? `${el.tagName} ${(el.textContent ?? "").slice(0, 30)}` : ""
    })
    if (outside) out.push(outside)
  }
  return out
}

const OPENERS = [
  ["shortcuts dialog", "Shift+?"],
  ["command palette", "Control+k"],
] as const

for (const [name, opener] of OPENERS) {
  for (const key of ["Tab", "Shift+Tab"]) {
    test(`${name}: ${key} never leaves the overlay`, async ({ page }) => {
      await launch(page)
      await page.keyboard.press("Tab")
      await page.keyboard.press(opener)
      await expect(page.getByRole("dialog")).toBeVisible()
      expect(await escapes(page, key, 12)).toEqual([])
    })
  }
}

test("shortcuts dialog: Shift+Tab from the first stop moves focus to a visible stop, never a display:none control", async ({ page }) => {
  await launch(page)
  await page.keyboard.press("Tab")
  await page.keyboard.press("Shift+?")
  await expect(page.getByRole("dialog")).toBeVisible()
  // Put a hidden button last in the dialog, then start from the first Tab stop (found by pressing Tab once from the popup).
  await page.evaluate(() => {
    const popup = document.querySelector<HTMLElement>('[role="dialog"]')!
    const hidden = document.createElement("button")
    hidden.id = "hidden-stop"
    hidden.style.display = "none"
    popup.append(hidden)
    popup.focus()
  })
  await page.keyboard.press("Tab")
  const first = await page.evaluate(() => {
    ;(document.activeElement as HTMLElement).dataset.first = "1"
    return true
  })
  expect(first).toBe(true)
  await page.keyboard.press("Shift+Tab")
  const landed = await page.evaluate(() => {
    const el = document.activeElement as HTMLElement
    return {
      moved: !el.dataset.first,
      hidden: el.id === "hidden-stop",
      inside: !!el.closest('[role="dialog"]'),
      visible: el.checkVisibility({ visibilityProperty: true }),
    }
  })
  expect(landed).toEqual({ moved: true, hidden: false, inside: true, visible: true })
})
