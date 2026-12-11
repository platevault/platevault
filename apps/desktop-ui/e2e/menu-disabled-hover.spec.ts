import { expect, test } from "@playwright/test"

// jsdom has no hit testing: a disabled menu item must still receive the pointer, or its reason never shows on hover.
for (const scheme of ["light", "dark"] as const) {
  test(`a disabled menu item shows its reason on a real hover (${scheme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 })
    await page.emulateMedia({ colorScheme: scheme })
    await page.goto("/#/design-system")
    await page.getByRole("button", { name: "Master" }).first().click()
    const item = page.getByRole("menuitem", { name: "Archive" })
    await item.hover()
    const tip = page.locator("[data-slot=tooltip-content]")
    await expect(tip).toBeVisible()
    await expect(tip).toContainText("Project")
    console.log(scheme, "tooltip rect", JSON.stringify(await tip.boundingBox()), "item rect", JSON.stringify(await item.boundingBox()))
  })
}
