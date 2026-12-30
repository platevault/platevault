/** The backdrop must dim the page enough that content behind a dialog is not left legible (astro_plan-g2aeo d). */
import { render } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { AlertDialog, AlertDialogContent, AlertDialogTitle } from "./alert-dialog"
import { Dialog, DialogContent, DialogTitle } from "./dialog"

describe("dialog backdrop", () => {
  it("dims the page to 70% black for Dialog", () => {
    render(
      <Dialog open>
        <DialogContent>
          <DialogTitle>t</DialogTitle>
        </DialogContent>
      </Dialog>,
    )
    expect(document.querySelector('[data-slot="dialog-overlay"]')).toHaveClass("bg-black/70")
  })

  it("dims the page to 70% black for AlertDialog", () => {
    render(
      <AlertDialog open>
        <AlertDialogContent>
          <AlertDialogTitle>t</AlertDialogTitle>
        </AlertDialogContent>
      </AlertDialog>,
    )
    expect(document.querySelector('[data-slot="alert-dialog-overlay"]')).toHaveClass("bg-black/70")
  })
})
