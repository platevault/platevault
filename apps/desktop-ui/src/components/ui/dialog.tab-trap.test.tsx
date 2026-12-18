/** The dialog Tab trap skips controls with no layout box (a `display:none` ancestor), so Shift+Tab lands on the last visible control. */
import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it } from "vitest"
import { Dialog, DialogContent, DialogTitle } from "./dialog"

function Trapped() {
  return (
    <Dialog open>
      <DialogContent showCloseButton={false}>
        <DialogTitle>t</DialogTitle>
        <button type="button">first</button>
        <button type="button">last</button>
        <div style={{ display: "none" }}>
          <button type="button">hidden</button>
        </div>
      </DialogContent>
    </Dialog>
  )
}

describe("dialog Tab trap and hidden controls", () => {
  it("Shift+Tab from the first control wraps to the last visible one, not a hidden trailing one", async () => {
    render(<Trapped />)
    await screen.findByRole("dialog")
    const user = userEvent.setup()
    const hidden = document.querySelector<HTMLElement>("[style*='display: none'] button")
    expect(hidden?.getClientRects()).toHaveLength(0)
    screen.getByRole("button", { name: "first" }).focus()
    await user.tab({ shift: true })
    expect(screen.getByRole("button", { name: "last" })).toHaveFocus()
  })

  it("Tab from the last visible control wraps to the first", async () => {
    render(<Trapped />)
    await screen.findByRole("dialog")
    const user = userEvent.setup()
    screen.getByRole("button", { name: "last" }).focus()
    await user.tab()
    expect(screen.getByRole("button", { name: "first" })).toHaveFocus()
  })
})
