import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it, vi } from "vitest"
import type { Blocker, StepFlow } from "./contracts"
import { LiveAnnouncer } from "./feedback"
import { TextField } from "./fields"
import { FormDialog } from "./form-dialog"
import { Refusal } from "./refusal"
import { ConfirmDialog } from "./confirm-dialog"
import { BlockersBody, BlockersPreview } from "./previews"
import { StepFooter } from "./step-flow"
import { FieldBlockersProvider } from "./field-blockers-context"

const NAME: Blocker = { field: "name", label: "Name is missing" }
const SUBJECT: Blocker = { field: "subject", label: "Pick a subject" }
const HELD: Blocker = { label: "Another Project holds the session" }

function Dialog({ blockers, run }: { blockers: Blocker[]; run: () => void }) {
  return (
    <>
      <LiveAnnouncer />
      <FormDialog open onOpenChange={() => {}} title="New Project" confirm={{ id: "create", label: "Create", kind: "primary", run }} blockers={blockers}>
        <TextField label="Name" field="name" value="" onChange={() => {}} />
        <TextField label="Subject" field="subject" value="" onChange={() => {}} />
      </FormDialog>
    </>
  )
}

describe("FormDialog blockers", () => {
  it("marks each blocked field, keeps the action enabled and, on click, focuses the first field and runs nothing", async () => {
    const run = vi.fn()
    render(<Dialog blockers={[SUBJECT, NAME]} run={run} />)
    const create = await screen.findByRole("button", { name: "Create" })
    expect(create).toBeEnabled()
    // A fresh form opens without red fields; they show once the action is chosen.
    expect(screen.getByRole("textbox", { name: "Subject" })).not.toHaveAttribute("aria-invalid")
    await userEvent.setup().click(create)
    expect(screen.getByRole("textbox", { name: "Subject" })).toHaveAccessibleDescription("Pick a subject")
    expect(screen.getByRole("textbox", { name: "Name" })).toHaveFocus()
    expect(screen.getByRole("textbox", { name: "Subject" })).toHaveAttribute("aria-invalid", "true")
    expect(run).not.toHaveBeenCalled()
  })

  it("keeps a blocker without a field standing: no field turns invalid and the action is unavailable", async () => {
    render(<Dialog blockers={[HELD]} run={vi.fn()} />)
    const create = await screen.findByRole("button", { name: "Create" })
    expect(create).toHaveAttribute("aria-disabled", "true")
    expect(screen.getByRole("textbox", { name: "Name" })).not.toHaveAttribute("aria-invalid")
  })
})

describe("BlockersBody", () => {
  it("lists standing blockers only", () => {
    render(<BlockersBody action="Apply blocked" reason="2 blockers" blockers={[NAME, HELD]} />)
    expect(screen.getByText(HELD.label)).toBeInTheDocument()
    expect(screen.queryByText(NAME.label)).not.toBeInTheDocument()
  })
})

/** Opens the "reason ▸" card of a refusal line or preview and returns the card. */
async function openCard(reason: string) {
  await userEvent.setup().click(screen.getByRole("button", { name: new RegExp(reason) }))
  return waitFor(() => {
    const card = document.querySelector<HTMLElement>("[data-preview]")
    if (!card) throw new Error("no card yet")
    return card
  })
}

describe("standing blockers only (FR-046)", () => {
  it("Refusal lists the blocker without a field and not the one with a field", async () => {
    render(<Refusal action="Can't apply" reason="2 blockers" blockers={[NAME, HELD]} />)
    const card = await openCard("2 blockers")
    expect(card).toHaveTextContent(HELD.label)
    expect(card).not.toHaveTextContent(NAME.label)
  })

  it("BlockersPreview lists the blocker without a field and not the one with a field", async () => {
    render(<BlockersPreview action="Can't apply" reason="2 blockers" blockers={[NAME, HELD]} />)
    const card = await openCard("2 blockers")
    expect(card).toHaveTextContent(HELD.label)
    expect(card).not.toHaveTextContent(NAME.label)
  })

  it("ConfirmDialog lists the blocker without a field and not the one with a field, and keeps the action unavailable", async () => {
    render(
      <ConfirmDialog
        open
        title="Apply changes?"
        confirm={{ label: "Apply", kind: "primary" }}
        blocked={{ action: "Apply blocked", reason: "2 blockers", blockers: [NAME, HELD] }}
        onConfirm={() => {}}
      />,
    )
    const dialog = await screen.findByRole("alertdialog", { name: "Apply changes?" })
    expect(dialog).toHaveTextContent("Apply blocked · 2 blockers")
    expect(dialog).toHaveTextContent(HELD.label)
    expect(dialog).not.toHaveTextContent(NAME.label)
    expect(screen.getByRole("button", { name: "Apply" })).toHaveAttribute("aria-disabled", "true")
  })
})

describe("StepFooter gate", () => {
  const flow = (blockers: Blocker[], run: () => void): StepFlow => ({
    steps: [{ id: "one", label: "One", state: "current", gate: { reason: "1 to fix", blockers } }],
    current: "one",
    ordered: true,
    proceed: { id: "proceed", label: "Proceed", run },
    next: null,
  })

  function Page({ blockers, run }: { blockers: Blocker[]; run: () => void }) {
    const gate = flow(blockers, run)
    return (
      <div>
        <FieldBlockersProvider blockers={blockers}>
          <TextField label="Name" field="name" value="" onChange={() => {}} />
        </FieldBlockersProvider>
        <StepFooter flow={gate} />
      </div>
    )
  }

  it("keeps Proceed enabled for field blockers and focuses the first invalid field instead of running", async () => {
    const run = vi.fn()
    render(<Page blockers={[NAME]} run={run} />)
    const proceed = screen.getByRole("button", { name: "Proceed" })
    expect(proceed).toBeEnabled()
    await userEvent.setup().click(proceed)
    expect(screen.getByRole("textbox", { name: "Name" })).toHaveFocus()
    expect(run).not.toHaveBeenCalled()
  })

  it("makes Proceed unavailable for a standing blocker", () => {
    render(<Page blockers={[HELD]} run={vi.fn()} />)
    expect(screen.getByRole("button", { name: "Proceed" })).toHaveAttribute("aria-disabled", "true")
  })
})
