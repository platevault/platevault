import { cleanup, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { PlanningFieldsCatalogue } from "./planning-fields"

afterEach(cleanup)

describe("Moon limits in the component catalogue", () => {
  it("marks an invalid cell and focuses it, with no added text and no Retry", async () => {
    const user = userEvent.setup()
    render(<PlanningFieldsCatalogue />)
    await user.click(screen.getByRole("button", { name: m.tonight_moon_limits() }))
    const dialog = await screen.findByRole("dialog", { name: m.tonight_moon_limits() })
    const cell = within(dialog).getAllByRole("spinbutton")[0] as HTMLElement
    await user.clear(cell)
    await user.type(cell, "999")
    const before = dialog.textContent
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(cell).toHaveAttribute("aria-invalid", "true")
    expect(cell).toHaveFocus()
    expect(dialog.textContent).toBe(before)
    expect(within(dialog).queryByRole("button", { name: m.verb_retry() })).toBeNull()
    expect(within(dialog).getByRole("button", { name: m.settings_save() })).not.toHaveAttribute("aria-disabled", "true")
  })
})
