/** A toast is a status message, not a dialog: screen readers and tools must not count it as one. */
import "@/test/jsdom-render"
import { act, cleanup, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import { showToast, Toaster } from "@/components/ui/toast"

afterEach(cleanup)

describe("Toast semantics", () => {
  it("renders a toast with an action as role=status, with no dialog and no aria-modal", async () => {
    const onClick = vi.fn()
    render(<Toaster />)
    act(() => {
      showToast({ title: "Marked Light_001.fits as Unusable.", action: { label: "Undo", onClick } })
    })
    const toast = await screen.findByRole("status")
    expect(toast).toHaveTextContent("Marked Light_001.fits as Unusable.")
    expect(toast).not.toHaveAttribute("aria-modal")
    expect(screen.queryByRole("dialog")).toBeNull()
    expect(screen.queryByRole("alertdialog")).toBeNull()
    const undo = screen.getByRole("button", { name: "Undo" })
    expect(undo.closest("[role=dialog],[role=alertdialog]")).toBeNull()
    await userEvent.click(undo)
    expect(onClick).toHaveBeenCalledOnce()
  })

  it("renders a toast without an action as role=status too", async () => {
    render(<Toaster />)
    act(() => {
      showToast({ title: "Rescan finished." })
    })
    expect(await screen.findByRole("status")).toHaveTextContent("Rescan finished.")
    expect(screen.queryByRole("dialog")).toBeNull()
  })
})
