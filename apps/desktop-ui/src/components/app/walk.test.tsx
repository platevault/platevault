import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet"
import { m } from "@/lib/i18n"
import { type CoachStep, CoachWalk } from "./walk"

// jsdom has no ResizeObserver; the walk only needs it to follow an anchor that resizes.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver

// jsdom lays nothing out: give the anchors a box so the walk finds them.
function anchor(id: string) {
  const element = document.createElement("button")
  element.dataset.anchor = id
  element.textContent = id
  element.getBoundingClientRect = () => new DOMRect(10, 10, 80, 20)
  document.body.append(element)
  return element
}

// Each test lays out its own anchors.
afterEach(() => {
  for (const element of document.querySelectorAll("[data-anchor]")) element.remove()
})

const steps: CoachStep[] = [
  { id: "one", title: "One", body: "First", anchors: ['[data-anchor="one"]'] },
  { id: "gone", title: "Gone", body: "No anchor", anchors: ['[data-anchor="none"]'] },
  { id: "two", title: "Two", body: "Second", anchors: ['[data-anchor="two"]'] },
]

describe("CoachWalk", () => {
  it("traps focus in its card, passes over a step without an anchor, and returns focus at the end", async () => {
    const user = userEvent.setup()
    const start = anchor("one")
    anchor("two")
    start.focus()
    const onEnd = vi.fn()
    render(<CoachWalk steps={steps} onEnd={onEnd} waitFrames={2} />)
    const card = await screen.findByRole("dialog", { name: "One" })
    expect(screen.getByText(`One. ${m.walk_step({ step: 1, total: 3 })}`)).toBeInTheDocument()
    await waitFor(() => expect(screen.getByRole("button", { name: m.walk_next() })).toHaveFocus())
    for (let i = 0; i < 3; i++) {
      await user.tab()
      expect(card).toContainElement(document.activeElement as HTMLElement)
    }
    await user.click(screen.getByRole("button", { name: m.walk_next() }))
    expect(await screen.findByRole("dialog", { name: "Two" })).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.walk_done() }))
    expect(onEnd).toHaveBeenCalledWith("done")
    await waitFor(() => expect(start).toHaveFocus())
  })

  it("at a raised stop the scrim takes clicks and a click behind the card keeps focus in the card", async () => {
    anchor("one")
    render(<CoachWalk steps={[{ id: "one", title: "One", body: "First", anchors: ['[data-anchor="one"]'], raised: true }]} onEnd={() => undefined} waitFrames={2} />)
    const root = await waitFor(() => {
      const found = document.querySelector<HTMLElement>("[data-coach-walk]")
      if (!found) throw new Error("no walk")
      return found
    })
    expect(root.className).not.toContain("pointer-events-none")
    const next = await screen.findByRole("button", { name: m.walk_done() })
    await waitFor(() => expect(next).toHaveFocus())
    const mouseDown = new MouseEvent("mousedown", { bubbles: true, cancelable: true })
    document.querySelector("[data-coach-scrim]")?.dispatchEvent(mouseDown)
    expect(mouseDown.defaultPrevented).toBe(true)
    const inside = new MouseEvent("mousedown", { bubbles: true, cancelable: true })
    next.dispatchEvent(inside)
    expect(inside.defaultPrevented).toBe(false)
  })

  it("at a raised stop over an open modal sheet, Next and Skip stay reachable by role and work", async () => {
    const user = userEvent.setup()
    anchor("one")
    const onEnd = vi.fn()
    render(
      <>
        <Sheet open>
          <SheetContent>
            <SheetTitle>Import sheet</SheetTitle>
          </SheetContent>
        </Sheet>
        <CoachWalk steps={[{ id: "one", title: "One", body: "First", anchors: ['[data-anchor="one"]'], raised: true }, { id: "two", title: "Two", body: "Second", anchors: ['[data-anchor="one"]'], raised: true }]} onEnd={onEnd} waitFrames={2} />
      </>
    )
    await screen.findByRole("dialog", { name: "Import sheet" })
    await user.click(await screen.findByRole("button", { name: m.walk_next() }))
    expect(await screen.findByRole("dialog", { name: "Two" })).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.walk_skip() }))
    expect(onEnd).toHaveBeenCalledWith("skipped")
  })

  it("over a modal sheet the walk neither shows nor navigates, and resumes at its step once the sheet closes", async () => {
    anchor("one")
    const onEnter = vi.fn()
    const walkSteps: CoachStep[] = [{ id: "one", title: "One", body: "First", anchors: ['[data-anchor="one"]'], onEnter }]
    const sheet = (open: boolean) => (
      <Sheet open={open}>
        <SheetContent>
          <SheetTitle>Apply sheet</SheetTitle>
        </SheetContent>
      </Sheet>
    )
    const view = render(sheet(true))
    await screen.findByRole("dialog", { name: "Apply sheet" })
    view.rerender(
      <>
        {sheet(true)}
        <CoachWalk steps={walkSteps} onEnd={() => undefined} waitFrames={2} />
      </>
    )
    await new Promise((resolve) => setTimeout(resolve, 100))
    expect(screen.queryByRole("dialog", { name: "One" })).toBeNull()
    expect(onEnter).not.toHaveBeenCalled()
    view.rerender(
      <>
        {sheet(false)}
        <CoachWalk steps={walkSteps} onEnd={() => undefined} waitFrames={2} />
      </>
    )
    expect(await screen.findByRole("dialog", { name: "One" })).toBeInTheDocument()
    expect(onEnter).toHaveBeenCalledTimes(1)
  })

  it("is not held on the stop after a raised stop by the sheet that raised stop opened", async () => {
    const user = userEvent.setup()
    anchor("one")
    const next = vi.fn()
    function Host() {
      const [sheet, setSheet] = useState(false)
      const walkSteps: CoachStep[] = [
        { id: "import", title: "Import", anchors: ['[data-anchor="one"]'], raised: true, onEnter: () => setSheet(true) },
        { id: "after", title: "After", anchors: ['[data-anchor="one"]'], onEnter: next },
      ]
      return (
        <>
          <Sheet open={sheet}>
            <SheetContent>
              <SheetTitle>Import sheet</SheetTitle>
            </SheetContent>
          </Sheet>
          <CoachWalk steps={walkSteps} onEnd={() => undefined} waitFrames={2} />
        </>
      )
    }
    render(<Host />)
    await screen.findByRole("dialog", { name: "Import sheet" })
    await user.click(await screen.findByRole("button", { name: m.walk_next() }))
    expect(await screen.findByRole("dialog", { name: "After" })).toBeInTheDocument()
    expect(next).toHaveBeenCalledTimes(1)
  })

  it("ends as skipped on Escape", async () => {
    const user = userEvent.setup()
    anchor("one")
    const onEnd = vi.fn()
    render(<CoachWalk steps={steps} onEnd={onEnd} waitFrames={2} />)
    await screen.findByRole("dialog", { name: "One" })
    await user.keyboard("{Escape}")
    expect(onEnd).toHaveBeenCalledWith("skipped")
  })

  it("offers Skip and Close on its first step, as named buttons Tab reaches", async () => {
    const user = userEvent.setup()
    anchor("one")
    render(<CoachWalk steps={steps} onEnd={vi.fn()} waitFrames={2} />)
    const card = await screen.findByRole("dialog", { name: "One" })
    await waitFor(() => expect(within(card).getByRole("button", { name: m.walk_next() })).toHaveFocus())
    const reached = new Set<Element | null>()
    for (let i = 0; i < 4; i++) {
      await user.tab()
      reached.add(document.activeElement)
    }
    for (const name of [m.walk_skip(), m.verb_close(), m.walk_next()]) {
      const button = within(card).getByRole("button", { name })
      expect(reached).toContain(button)
    }
  })

  it.each([
    ["Close", (user: ReturnType<typeof userEvent.setup>) => user.click(screen.getByRole("button", { name: m.verb_close() }))],
    ["Escape", (user: ReturnType<typeof userEvent.setup>) => user.keyboard("{Escape}")],
  ])("ends as skipped on %s at a middle step and returns focus", async (_how, leave) => {
    const user = userEvent.setup()
    const start = anchor("one")
    anchor("two")
    const three: CoachStep[] = [...steps.filter((s) => s.id !== "gone"), { id: "three", title: "Three", body: "Third", anchors: ['[data-anchor="two"]'] }]
    start.focus()
    const onEnd = vi.fn()
    render(<CoachWalk steps={three} onEnd={onEnd} waitFrames={2} />)
    await screen.findByRole("dialog", { name: "One" })
    await user.click(screen.getByRole("button", { name: m.walk_next() }))
    expect(await screen.findByRole("dialog", { name: "Two" })).toBeInTheDocument()
    await leave(user)
    expect(onEnd).toHaveBeenCalledWith("skipped")
    await waitFor(() => expect(start).toHaveFocus())
  })

  it("puts the card beside the anchor with an arrow, never over it", async () => {
    anchor("one")
    render(<CoachWalk steps={steps} onEnd={vi.fn()} waitFrames={2} />)
    const card = await screen.findByRole("dialog", { name: "One" })
    expect(card).toHaveAttribute("data-coach-side", "right")
    expect(card.querySelector("[data-coach-arrow]")).not.toBeNull()
    // The anchor spans x 6..94 once padded; the card starts to its right.
    expect(Number.parseFloat(card.style.left)).toBeGreaterThan(94)
  })
})
