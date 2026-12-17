import { fireEvent, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { describe, expect, it, vi } from "vitest"
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog"
import { m } from "@/lib/i18n"
import type { Action } from "./contracts"
import { TextField } from "./fields"
import { ActionButton } from "./actions"
import { RowActions } from "./row-actions"
import { blockedByErrors, DialogFooter, FormDialog, useDialogForm } from "./form-dialog"

/** Fails unless each element comes after the one before it in document order. */
function expectInOrder(...elements: HTMLElement[]) {
  for (const [index, element] of elements.slice(1).entries()) {
    expect(elements[index]!.compareDocumentPosition(element) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  }
}

/** A dialog with one text field, where Enter submits the form by implicit submission. */
function OneFieldDialog({ confirm }: { confirm: Action }) {
  const [name, setName] = useState("M 31 Ha")
  return (
    <FormDialog open onOpenChange={() => {}} title="Edit run" confirm={confirm}>
      <TextField label="Name" value={name} onChange={setName} />
    </FormDialog>
  )
}

describe("DialogFooter", () => {
  it("puts Cancel first, then Skip, then the dialog's action", async () => {
    render(
      <Dialog open>
        <DialogContent>
          <DialogTitle>Edit run</DialogTitle>
          <DialogFooter confirm={{ id: "save", label: "Save", kind: "primary", run: vi.fn() }} skip={{ id: "skip", label: "Skip", run: vi.fn() }} />
        </DialogContent>
      </Dialog>,
    )
    const dialog = await screen.findByRole("dialog", { name: "Edit run" })
    const cancel = within(dialog).getByRole("button", { name: m.verb_cancel() })
    const skip = within(dialog).getByRole("button", { name: "Skip" })
    const save = within(dialog).getByRole("button", { name: "Save" })
    expectInOrder(cancel, skip, save)
  })
})

describe("FormDialog", () => {
  it("submits on Enter in a field while the action is available", async () => {
    const user = userEvent.setup()
    const run = vi.fn()
    render(<OneFieldDialog confirm={{ id: "save", label: "Save", kind: "primary", run }} />)
    await user.type(await screen.findByRole("textbox", { name: "Name" }), "{Enter}")
    expect(run).toHaveBeenCalledOnce()
  })

  it("does not submit on Enter while the action is unavailable", async () => {
    const user = userEvent.setup()
    const run = vi.fn()
    const unavailable = { action: "Save", reason: "The name is taken", blockers: [] }
    render(<OneFieldDialog confirm={{ id: "save", label: "Save", kind: "primary", run, unavailable }} />)
    await user.type(await screen.findByRole("textbox", { name: "Name" }), "{Enter}")
    expect(run).not.toHaveBeenCalled()
  })

  // A one-field form submits on Enter even without a submit button (implicit submission).
  it("never runs a destructive action on Enter in a field, while a click still runs it", async () => {
    const user = userEvent.setup()
    const run = vi.fn()
    render(<OneFieldDialog confirm={{ id: "delete", label: "Delete run", kind: "destructive", run }} />)
    await user.type(await screen.findByRole("textbox", { name: "Name" }), "{Enter}")
    expect(run).not.toHaveBeenCalled()
    await user.click(screen.getByRole("button", { name: "Delete run" }))
    expect(run).toHaveBeenCalledOnce()
  })

  it("asks first when its action has a confirm: Cancel keeps the form, the review's action runs it and closes both (astro-plan-6bh3p)", async () => {
    const user = userEvent.setup()
    const run = vi.fn()
    function Review() {
      const [open, setOpen] = useState(true)
      const moveAll: Action = {
        id: "move-all",
        label: "Move all to Trash",
        kind: "destructive",
        confirm: { title: "Move 2 copies to Trash?", groups: [{ label: "M31_L_0001.fits", rows: [{ file: "M31_L_0001.fits", from: "/Volumes/Spare/M31", action: "trash", size: 1024, sha256: "ab12" }], defaultOpen: true }], confirm: { label: "Move to Trash", kind: "destructive" } },
        run,
      }
      return (
        <FormDialog open={open} onOpenChange={setOpen} title="Duplicates" size="lg" confirm={moveAll}>
          <TextField label="Name" value="" onChange={() => {}} />
        </FormDialog>
      )
    }
    render(<Review />)
    await user.click(await screen.findByRole("button", { name: "Move all to Trash" }))
    const review = await screen.findByRole("alertdialog", { name: "Move 2 copies to Trash?" })
    expect(within(review).getByRole("table", { name: "M31_L_0001.fits" })).toBeInTheDocument()
    expect(within(review).getByText("ab12")).toBeInTheDocument()
    await user.click(within(review).getByRole("button", { name: m.verb_cancel() }))
    await vi.waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(run).not.toHaveBeenCalled()
    expect(screen.getByRole("dialog", { name: "Duplicates" })).toBeInTheDocument()

    await user.click(screen.getByRole("button", { name: "Move all to Trash" }))
    await user.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Move to Trash" }))
    expect(run).toHaveBeenCalledOnce()
    await vi.waitFor(() => expect(screen.queryByRole("dialog", { name: "Duplicates" })).toBeNull())
  })
})

/** A ListSection-style opener: an ActionButton whose action opens a controlled FormDialog from state. */
function OpenedFromState() {
  const [open, setOpen] = useState(false)
  const add: Action = { id: "add", label: "Add camera", opensDialog: true, run: () => setOpen(true) }
  return (
    <>
      <ActionButton action={add} />
      <FormDialog open={open} onOpenChange={setOpen} title="Add camera" confirm={{ id: "save", label: "Add camera", kind: "primary", run: () => undefined }}>
        <TextField label="Name" value="" onChange={() => {}} autoFocus />
      </FormDialog>
    </>
  )
}

describe("FormDialog focus return (WCAG 2.4.3)", () => {
  it("Escape returns focus to the button that opened a dialog from state", async () => {
    const user = userEvent.setup()
    render(<OpenedFromState />)
    await user.tab()
    const opener = screen.getByRole("button", { name: "Add camera…" })
    expect(opener).toHaveFocus()
    await user.keyboard("{Enter}")
    await screen.findByRole("dialog")
    await user.keyboard("{Escape}")
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(opener).toHaveFocus()
  })

  it("Escape after a row menu's Edit… returns focus to the row's ⋯ button", async () => {
    function RowEdit() {
      const [open, setOpen] = useState(false)
      return (
        <>
          <RowActions name="ASI2600MM" items={[{ id: "edit", label: "Edit", opensDialog: true, run: () => setOpen(true) }]} />
          <FormDialog open={open} onOpenChange={setOpen} title="Edit ASI2600MM" confirm={{ id: "save", label: "Save", kind: "primary", run: () => undefined }}>
            <TextField label="Name" value="" onChange={() => {}} autoFocus />
          </FormDialog>
        </>
      )
    }
    const user = userEvent.setup()
    render(<RowEdit />)
    await user.tab()
    const trigger = screen.getByRole("button", { name: m.actions_for({ name: "ASI2600MM" }) })
    expect(trigger).toHaveFocus()
    await user.keyboard("{Enter}")
    await user.click(await screen.findByRole("menuitem", { name: /^Edit/ }))
    await screen.findByRole("dialog")
    await user.keyboard("{Escape}")
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(trigger).toHaveFocus()
  })
})

describe("form checks", () => {
  it("blockedByErrors names each distinct failing field once, and nothing when the fields pass", () => {
    expect(blockedByErrors(m, "Save", { name: undefined })).toBeUndefined()
    expect(blockedByErrors(m, "Save", { name: "Name is required", alias: "Name is required", gain: "Gain must be 0 or more" })).toEqual({
      action: m.actions_blocked({ action: "Save" }),
      reason: m.refusal_blockers({ count: 2 }),
      blockers: [{ label: "Name is required" }, { label: "Gain must be 0 or more" }],
    })
  })

  it("useDialogForm shows a field's message only once the user changed it, and starts over on each opening", async () => {
    function NameDialog() {
      const [open, setOpen] = useState(false)
      const { values, set, shown } = useDialogForm(open, () => ({ name: "" }))
      const errors = { name: values.name ? undefined : "Name is required" }
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            Edit
          </button>
          <FormDialog open={open} onOpenChange={setOpen} title="Edit run" confirm={{ id: "save", label: "Save", kind: "primary", run: vi.fn() }}>
            <TextField label="Name" value={values.name} onChange={(name) => set({ name })} error={shown(errors, "name")} />
          </FormDialog>
        </>
      )
    }
    const user = userEvent.setup()
    render(<NameDialog />)
    await user.click(screen.getByRole("button", { name: "Edit" }))
    const name = await screen.findByRole("textbox", { name: "Name" })
    expect(screen.queryByText("Name is required")).toBeNull()

    await user.type(name, "M")
    await user.clear(name)
    expect(screen.getByText("Name is required")).toBeInTheDocument()

    await user.keyboard("{Escape}")
    await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await user.click(screen.getByRole("button", { name: "Edit" }))
    expect(await screen.findByRole("textbox", { name: "Name" })).toHaveValue("")
    expect(screen.queryByText("Name is required")).toBeNull()
  })
})

describe("busy dialog (astro-plan-u9k3r)", () => {
  function Busy() {
    const never = new Promise<void>(() => {})
    return (
      <FormDialog open onOpenChange={() => {}} title="Rename run" confirm={{ id: "save", label: "Save", kind: "primary", run: () => never }}>
        <TextField label="Name" value="M 31" onChange={() => {}} />
      </FormDialog>
    )
  }

  it("keeps the action's label and one icon-or-spinner slot while busy, so the footer does not reflow", async () => {
    const user = userEvent.setup()
    render(<Busy />)
    const save = await screen.findByRole("button", { name: "Save" })
    expect(save.querySelector("svg")).toBeNull()
    await user.click(save)
    const busy = await screen.findByRole("button", { name: "Save" })
    expect(busy).toHaveAttribute("aria-busy", "true")
    // The spinner overlays the label (no icon to replace): the label stays in the DOM and takes the same room.
    expect(busy.querySelectorAll("svg")).toHaveLength(1)
    expect(busy.querySelector("svg")).toHaveClass("absolute")
    expect(within(busy).getByText("Save")).toHaveClass("opacity-0")
  })

  it("keeps focus in the dialog when the commit disables the focused field, as Chromium blurs it on disabling", async () => {
    // jsdom keeps focus on a control that becomes disabled; Chromium drops it to the body. Model that on the fieldset.
    const original = Object.getOwnPropertyDescriptor(HTMLFieldSetElement.prototype, "disabled")!
    Object.defineProperty(HTMLFieldSetElement.prototype, "disabled", {
      ...original,
      set(this: HTMLFieldSetElement, value: boolean) {
        if (value && document.activeElement instanceof HTMLElement && this.contains(document.activeElement)) document.activeElement.blur()
        original.set!.call(this, value)
      },
    })
    try {
      const user = userEvent.setup()
      render(<Busy />)
      const name = await screen.findByRole("textbox", { name: "Name" })
      await user.click(name)
      await user.keyboard("{Enter}")
      const action = await screen.findByRole("button", { name: "Save" })
      expect(action).toHaveAttribute("aria-busy", "true")
      expect(action).toHaveFocus()
      expect(screen.getByRole("dialog")).toContainElement(document.activeElement as HTMLElement)
    } finally {
      Object.defineProperty(HTMLFieldSetElement.prototype, "disabled", original)
    }
  })

  it("keeps the label it showed before the attempt while busy, so a Retry does not widen or wrap the action", async () => {
    const user = userEvent.setup()
    const run = vi.fn().mockRejectedValueOnce(new Error("offline")).mockImplementation(() => new Promise<void>(() => {}))
    render(
      <FormDialog open onOpenChange={() => {}} title="Rename run" confirm={{ id: "save", label: "Save changes now", kind: "primary", run }}>
        <TextField label="Name" value="M 31" onChange={() => {}} />
      </FormDialog>,
    )
    await user.click(await screen.findByRole("button", { name: "Save changes now" }))
    const retry = await screen.findByRole("button", { name: m.verb_retry() })
    await vi.waitFor(() => expect(retry).not.toHaveAttribute("aria-busy"))
    await user.click(retry)
    // The same label, now busy; the longer idle label never appears, so the box cannot change (jsdom has no layout to measure).
    await vi.waitFor(() => expect(retry).toHaveAttribute("aria-busy", "true"))
    expect(within(retry).getByText(m.verb_retry())).toBeInTheDocument()
    expect(screen.queryByText("Save changes now")).toBeNull()
  })
})

/** A page button that opens the dialog from state, as New Project… does. */
function OpenerPage() {
  const [open, setOpen] = useState(false)
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        New Project…
      </button>
      {open ? (
        <FormDialog open onOpenChange={(next) => !next && setOpen(false)} title="New Project" confirm={{ id: "create", label: "Create", kind: "primary", run: vi.fn() }}>
          <TextField label="Name" value="" onChange={() => {}} />
        </FormDialog>
      ) : null}
    </>
  )
}

/** One press on the backdrop, as a browser sends it; `detail` is the click count. */
function pressBackdrop(detail: number) {
  const backdrop = document.querySelector<HTMLElement>('[data-slot="dialog-overlay"]')!
  for (const type of ["pointerDown", "mouseDown", "pointerUp", "mouseUp", "click"] as const) fireEvent[type](backdrop, { detail, button: 0 })
}

describe("FormDialog opened by a double-click", () => {
  it("stays open: the second click of the double-click does not dismiss it", async () => {
    const user = userEvent.setup()
    render(<OpenerPage />)
    await user.click(screen.getByRole("button", { name: "New Project…" }))
    pressBackdrop(2)
    expect(await screen.findAllByRole("dialog", { name: "New Project" })).toHaveLength(1)
  })

  it("is still dismissed by a single outside click", async () => {
    const user = userEvent.setup()
    render(<OpenerPage />)
    await user.click(screen.getByRole("button", { name: "New Project…" }))
    expect(await screen.findByRole("dialog", { name: "New Project" })).toBeInTheDocument()
    pressBackdrop(1)
    expect(screen.queryByRole("dialog", { name: "New Project" })).not.toBeInTheDocument()
  })
})
