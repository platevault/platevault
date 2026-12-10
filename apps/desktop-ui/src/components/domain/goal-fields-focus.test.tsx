import { render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { DEFAULT_GOAL, GoalValuesEditor } from "./goal-fields"
import type { GoalTemplateValue } from "./goal-fields"

function Harness() {
  const [values, setValues] = useState<GoalTemplateValue[]>([
    { channel: "Ha", ...DEFAULT_GOAL },
    { channel: "Ha", ...DEFAULT_GOAL, integrationS: null, frameCount: 60 },
  ])
  return <GoalValuesEditor values={values} channels={["Ha"]} onChange={setValues} />
}

describe("GoalValuesEditor", () => {
  it("keeps keyboard focus on the unit control after the unit changes", async () => {
    const user = userEvent.setup()
    render(<Harness />)
    const group = screen.getByRole("group", { name: m.goal_channel_goal({ channel: m.goal_channel_hours({ channel: "Ha" }) }) })
    const frames = within(group).getByRole("button", { name: m.goal_frames() })
    frames.focus()
    await user.keyboard("{Enter}")
    const after = screen.getAllByRole("group").find((g) => within(g).queryAllByRole("button", { name: m.goal_frames() }).length > 0)!
    expect(within(after).getByRole("button", { name: m.goal_frames() })).toHaveFocus()
  })
})
