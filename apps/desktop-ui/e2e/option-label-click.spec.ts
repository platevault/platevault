import { expect, test } from "@playwright/test"

// jsdom emulates label activation; a real browser decides whether a click on an option's name or swatch, away from its
// radio or box, selects it (rc.4 F-30: Theme swatches, checkbox options such as New Project > Rigs).
test("clicking a theme's name or swatch selects it", async ({ page }) => {
  await page.goto("/#/design-system")
  const html = page.locator("html")
  const nord = page.locator("[data-theme-option=nord]").first()
  await nord.scrollIntoViewIfNeeded()
  await nord.getByText("Nord", { exact: true }).click()
  await expect(html).toHaveAttribute("data-theme", "nord")
  await page.locator("[data-theme-option=dracula]").first().locator("[data-theme]").click()
  await expect(html).toHaveAttribute("data-theme", "dracula")
})

test("clicking a checkbox's label text toggles it", async ({ page }) => {
  await page.goto("/#/design-system")
  const group = page.locator("[data-slot=checkbox-group]").first()
  const label = group.locator("label").first()
  await label.scrollIntoViewIfNeeded()
  const box = label.getByRole("checkbox")
  const before = await box.getAttribute("aria-checked")
  const rect = await label.boundingBox()
  if (!rect) throw new Error("label has no box")
  // The right end of the label: its text, clear of the box and the box's enlarged hit area.
  await label.click({ position: { x: rect.width - 2, y: rect.height / 2 } })
  await expect(box).toHaveAttribute("aria-checked", before === "true" ? "false" : "true")
})
