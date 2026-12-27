import { fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import type { Facet, Preset } from "./contracts"
import { FilterBar } from "./filter-bar"

const PRESETS: Preset[] = [
  { id: "tonight", label: "Tonight", source: "builtin" },
  { id: "deep", label: "Deep sky", source: "custom" },
]

/** Presets ▾ › Delete › "Deep sky": the item opens the confirmation, and deletes nothing yet. */
async function chooseDelete() {
  const user = userEvent.setup()
  const remove = vi.fn()
  render(<FilterBar presets={{ items: PRESETS, apply: vi.fn(), remove }} />)
  await user.click(screen.getByRole("button", { name: m.filter_bar_presets() }))
  await user.click(await screen.findByRole("menuitem", { name: m.filter_bar_preset_delete() }))
  // The submenu item is pressed while the submenu still animates open, so it is clicked directly.
  fireEvent.click(await screen.findByRole("menuitem", { name: "Deep sky" }))
  const dialog = await screen.findByRole("alertdialog", { name: m.filter_bar_preset_delete_title({ name: "Deep sky" }) })
  expect(remove).not.toHaveBeenCalled()
  return { user, remove, dialog }
}

describe("FilterBar: deleting a saved preset", () => {
  it("deletes the preset on Delete in the confirmation", async () => {
    const { user, remove, dialog } = await chooseDelete()
    await user.click(within(dialog).getByRole("button", { name: m.filter_bar_preset_delete() }))
    expect(remove).toHaveBeenCalledExactlyOnceWith("deep")
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
  })

  it("deletes nothing on Cancel", async () => {
    const { user, remove, dialog } = await chooseDelete()
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(remove).not.toHaveBeenCalled()
  })

  it("deletes nothing on Escape", async () => {
    const { user, remove } = await chooseDelete()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(remove).not.toHaveBeenCalled()
  })
})

describe("FilterBar: a range facet", () => {
  const OPTIONS = [
    { value: "60", label: "60 s" },
    { value: "120", label: "120 s" },
    { value: "300", label: "300 s" },
  ]
  const facet = (value: string[]): Facet => ({ id: "exposure-range", label: "Exposure", kind: "range", bounds: ["Exposure from", "Exposure to"], options: OPTIONS, value })

  it("sets one bound at a time and keeps the other", async () => {
    const user = userEvent.setup()
    const onChange = vi.fn()
    render(<FilterBar facets={{ items: [facet(["", "300"])], onChange }} />)
    await user.click(screen.getByRole("button", { name: "Exposure: – 300 s" }))
    await user.click((await screen.findAllByRole("menuitemradio", { name: "120 s" }))[0]!)
    expect(onChange).toHaveBeenCalledExactlyOnceWith({ "exposure-range": ["120", "300"] })
  })

  it("shows one chip for both bounds, and removing it clears the range", async () => {
    const user = userEvent.setup()
    const onChange = vi.fn()
    render(<FilterBar facets={{ items: [facet(["120", "300"])], onChange }} />)
    const remove = screen.getAllByRole("button", { name: m.filters_remove({ name: "Exposure: 120 s – 300 s" }) })
    expect(remove).toHaveLength(1)
    await user.click(remove[0]!)
    expect(onChange).toHaveBeenCalledExactlyOnceWith({ "exposure-range": [] })
  })

  it("shows no chip while both ends are open", () => {
    render(<FilterBar facets={{ items: [facet(["", ""])], onChange: vi.fn() }} />)
    expect(screen.queryByText(/–/)).toBeNull()
  })
})
