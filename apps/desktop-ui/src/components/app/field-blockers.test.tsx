import { render, renderHook, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useRef } from "react"
import { describe, expect, it } from "vitest"
import type { Blocker } from "./contracts"
import { LiveAnnouncer } from "./feedback"
import { TextField } from "./fields"
import { splitBlockers, useFieldBlockers } from "./field-blockers"

const NAME: Blocker = { field: "name", label: "Name is missing" }
const SUBJECT: Blocker = { field: "subject", label: "Pick a subject" }
const HELD: Blocker = { label: "Another Project holds the session" }

describe("splitBlockers", () => {
  it("keeps a blocker without a field standing and never lists a field blocker there", () => {
    const { byField, standing } = splitBlockers([NAME, HELD, SUBJECT, { field: "", label: "no id" }])
    expect(standing.map((b) => b.label)).toEqual(["Another Project holds the session", "no id"])
    expect([...byField.keys()]).toEqual(["name", "subject"])
  })

  it("groups several blockers of one field in order", () => {
    const { byField } = splitBlockers([NAME, { field: "name", label: "Name is taken" }])
    expect(byField.get("name")?.map((b) => b.label)).toEqual(["Name is missing", "Name is taken"])
  })
})

/** Two invalid fields: the subject is declared first in the data, the name first on screen. */
function Form({ blockers, onRun }: { blockers: Blocker[]; onRun: () => void }) {
  const ref = useRef<HTMLFormElement>(null)
  const { errors, focusFirstInvalid } = useFieldBlockers(blockers)
  return (
    <>
      <LiveAnnouncer />
      <form ref={ref} onSubmit={(event) => event.preventDefault()}>
        <TextField label="Name" value="" onChange={() => {}} error={errors.name} />
        <TextField label="Subject" value="" onChange={() => {}} error={errors.subject} />
        <button type="button" onClick={() => !focusFirstInvalid(ref.current) && onRun()}>
          Create
        </button>
      </form>
    </>
  )
}

describe("useFieldBlockers", () => {
  it("maps field blockers to messages and standing ones apart", () => {
    const { result } = renderHook(() => useFieldBlockers([SUBJECT, HELD]))
    expect(result.current.errors).toEqual({ subject: ["Pick a subject"] })
    expect(result.current.standing).toEqual([HELD])
  })

  it("focuses the first invalid field in reading order, announces 2 and runs nothing", async () => {
    let ran = 0
    const { container } = render(<Form blockers={[SUBJECT, NAME]} onRun={() => (ran += 1)} />)
    await userEvent.setup().click(screen.getByRole("button", { name: "Create" }))
    expect(screen.getByRole("textbox", { name: "Name" })).toHaveFocus()
    expect(screen.getByRole("textbox", { name: "Subject" })).toHaveAttribute("aria-invalid", "true")
    expect(screen.getByRole("textbox", { name: "Name" })).toHaveAccessibleDescription("Name is missing")
    await waitFor(() => expect(container.querySelector("[data-live-announcer]")).toHaveTextContent("2 fields need attention"))
    expect(ran).toBe(0)
  })

  it("runs the action when no field is invalid", async () => {
    let ran = 0
    render(<Form blockers={[HELD]} onRun={() => (ran += 1)} />)
    await userEvent.setup().click(screen.getByRole("button", { name: "Create" }))
    expect(ran).toBe(1)
  })
})
