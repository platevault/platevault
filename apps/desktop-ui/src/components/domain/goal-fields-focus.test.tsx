import { act, fireEvent, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { DEFAULT_GOAL, GoalValuesEditor } from "./goal-fields"
import type { GoalTemplateValue } from "./goal-fields"

const haHours: GoalTemplateValue = { channel: "Ha", ...DEFAULT_GOAL }
const haFrames: GoalTemplateValue = { channel: "Ha", integrationS: null, frameCount: 60, qualityBar: { kind: "max-fwhm", maxArcsec: 3.5 } }

function Harness({ initial }: { initial: GoalTemplateValue[] }) {
  const [values, setValues] = useState(initial)
  return <GoalValuesEditor values={values} channels={["Ha", "OIII", "SII"]} onChange={setValues} />
}

const group = (channel: string) => screen.getByRole("group", { name: m.goal_channel_goal({ channel }) })
const removeButton = (channel: string) => screen.getByRole("button", { name: m.goal_remove_goal({ channel }) })

describe("GoalValuesEditor", () => {
  it("keeps keyboard focus on the unit control after the unit changes", async () => {
    const user = userEvent.setup()
    render(<Harness initial={[haHours, haFrames]} />)
    const frames = within(group(m.goal_channel_hours({ channel: "Ha" }))).getByRole("button", { name: m.goal_frames() })
    frames.focus()
    await user.keyboard("{Enter}")
    expect(frames).toBeInTheDocument()
    expect(frames).toHaveFocus()
  })

  it("keeps focus and values when a row's channel changes through the values prop", () => {
    const onChange = () => {}
    const before = [haHours, haFrames]
    const { rerender } = render(<GoalValuesEditor values={before} channels={[]} onChange={onChange} />)
    const amount = within(group(m.goal_channel_frames({ channel: "Ha" }))).getByLabelText(m.goal_frames())
    amount.focus()
    rerender(<GoalValuesEditor values={[haHours, { ...haFrames, channel: "SII" }]} channels={[]} onChange={onChange} />)
    const sii = group("SII")
    expect(within(sii).getByLabelText(m.goal_frames())).toBe(amount)
    expect(amount).toHaveFocus()
    expect(amount).toHaveValue(60)
    expect(within(sii).getByLabelText(m.goal_fwhm_max())).toHaveValue(3.5)
  })

  it("removing the first of two rows keeps the second's values and focuses its Remove", async () => {
    const user = userEvent.setup()
    render(<Harness initial={[haHours, { ...haFrames, channel: "OIII" }]} />)
    await user.click(removeButton("Ha"))
    const oiii = group("OIII")
    expect(within(oiii).getByLabelText(m.goal_frames())).toHaveValue(60)
    expect(within(oiii).getByLabelText(m.goal_fwhm_max())).toHaveValue(3.5)
    expect(removeButton("OIII")).toHaveFocus()
  })

  it("with twin Ha rows, removing the first leaves focus on the second row's own Remove", () => {
    render(<Harness initial={[haHours, haFrames]} />)
    const second = removeButton(m.goal_channel_frames({ channel: "Ha" }))
    second.focus()
    act(() => fireEvent.click(removeButton(m.goal_channel_hours({ channel: "Ha" }))))
    expect(second).toBeInTheDocument()
    expect(second).toHaveFocus()
    expect(second).toHaveAccessibleName(m.goal_remove_goal({ channel: "Ha" }))
    // The survivor is the frames goal, and its own Remove removes it.
    expect(within(group("Ha")).getByLabelText(m.goal_frames())).toHaveValue(60)
    act(() => fireEvent.click(second))
    expect(screen.queryAllByRole("group")).toHaveLength(0)
    expect(screen.getByRole("button", { name: m.goal_add() })).toHaveFocus()
  })
})
