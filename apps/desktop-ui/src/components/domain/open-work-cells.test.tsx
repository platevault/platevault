import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render as rtlRender, type RenderOptions, renderHook, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it } from "vitest"
import type { HomeProject } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { TooltipProvider } from "@/components/ui/tooltip"
import { m } from "@/lib/i18n"
import { GoalsCell, StageCell, waitsText } from "./open-work-cells"

/** The cells read a Project's panel names through the query cache. */
const render = (ui: React.ReactElement, options?: RenderOptions) => rtlRender(ui, { wrapper: ({ children }) => <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>, ...options })

describe("waitsText", () => {
  it("names a calibration wait generically: the payload has a session id, not which master is missing", () => {
    const { result } = renderHook(() => useMessages())
    const text = waitsText(result.current, [{ kind: "suggestion_needs_calibration", sessionId: "dark-only-session" }])
    expect(text).toBe(result.current.home_wait_calibration())
    expect(text).toBe("Calibration needed")
    expect(text).not.toMatch(/flat/i)
  })

  it("shows a dash for no waits and each distinct wait once", () => {
    const { result } = renderHook(() => useMessages())
    expect(waitsText(result.current, [])).toBe("–")
    const cal = { kind: "suggestion_needs_calibration", sessionId: "a" } as const
    expect(waitsText(result.current, [cal, { ...cal, sessionId: "b" }])).toBe("Calibration needed")
  })
})

const tally = (frames: number, seconds: number | null) => ({ frames, seconds, unknownExposureFrames: 0, unknownImageTypeFrames: 0 })
const HA = { goal: { id: "g1", subjectId: "s1", kind: "frame_count", channel: "Ha", goalFrames: 120 }, inProject: tally(80, null), captured: tally(95, null), met: false, qualityBars: [], unknownForBar: 0 }
const OIII = { goal: { id: "g2", subjectId: "s1", kind: "integration", channel: "OIII", goalSeconds: 36_000 }, inProject: tally(10, 7200), captured: tally(10, 7200), met: false, qualityBars: [], unknownForBar: 0 }
const project = (goals: unknown[]) => ({ project: { id: "p", name: "Cygnus", lifecycle: "open", revision: 1, subjects: ["NGC 7000"], rigCount: 1, goalCount: goals.length }, goals, pendingChanges: 0, next: { kind: "open_view" } }) as unknown as HomeProject

/** The tooltip's label/value pairs, read as text rows. */
async function tipText(): Promise<string> {
  const content = await screen.findByText(m.home_goal_tip_channel(), { selector: "[data-slot=tooltip-content] *" }, { timeout: 2000 })
  return (content.closest("[data-slot=tooltip-content]") as HTMLElement).textContent ?? ""
}

describe("goal hover (owner B1)", () => {
  it("shows one goal's channel, target and current amount as labels and values when the bar is hovered", async () => {
    const user = userEvent.setup()
    render(
      <TooltipProvider>
        <GoalsCell project={project([HA])} />
      </TooltipProvider>,
    )
    await user.hover(document.querySelector("[data-goal-bar]") as HTMLElement)
    const text = await tipText()
    for (const part of [m.home_goal_tip_channel(), "Ha", m.home_goal_tip_target(), "120 frames", m.home_goal_tip_done(), "80 frames"]) expect(text).toContain(part)
  })

  it("shows every goal when the bar is keyboard-focused", async () => {
    const user = userEvent.setup()
    render(
      <TooltipProvider>
        <GoalsCell project={project([HA, OIII])} />
      </TooltipProvider>,
    )
    await user.tab()
    const text = await tipText()
    for (const part of ["Ha", "120 frames", "80 frames", "OIII", "10h", "2h"]) expect(text).toContain(part)
  })

  it("shows the same goals when the stage pips are hovered or focused", async () => {
    const user = userEvent.setup()
    render(
      <TooltipProvider>
        <StageCell project={project([HA])} />
      </TooltipProvider>,
    )
    await user.tab()
    expect(document.activeElement?.querySelector("[data-pip]")).not.toBeNull()
    const text = await tipText()
    for (const part of ["Ha", "120 frames", "80 frames"]) expect(text).toContain(part)
  })

  it("describes the focused stage pips with each goal's channel, target and amount (accessibility tree)", async () => {
    const user = userEvent.setup()
    render(
      <TooltipProvider>
        <StageCell project={project([HA, OIII])} />
      </TooltipProvider>,
    )
    await user.tab()
    const trigger = document.activeElement as HTMLElement
    // jsdom gives a role-less div no name, so check what Chromium builds the name from: the trigger's content.
    // Stage only; the goals live in a sibling that aria-describedby points at.
    expect(trigger.textContent).toBe("Stage 5 of 5: ProcessProcess")
    expect(trigger).not.toContainElement(document.getElementById(trigger.getAttribute("aria-describedby") ?? ""))
    expect(trigger).toHaveAccessibleDescription(expect.stringContaining("Ha"))
    for (const part of ["120 frames", "80 frames", "OIII", "10h", "2h"]) expect(trigger).toHaveAccessibleDescription(expect.stringContaining(part))
  })
})

describe("mosaic goals (astro_plan-hzb2v)", () => {
  const goal = (id: string, groupId: string) => ({ ...OIII, goal: { ...OIII.goal, id, groupId, channel: "Ha" } })
  const group = (id: string, name: string) => ({ id, name, panel: true })
  /** Home's goals carry group ids; the stored names come from the Project's inputs. */
  const cell = (goals: unknown[], groups: ReturnType<typeof group>[]) => {
    const client = new QueryClient()
    client.setQueryData(libraryKey("projectInputs", "p"), { desired: { groups } })
    render(
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <GoalsCell project={project(goals)} />
        </TooltipProvider>
      </QueryClientProvider>,
    )
    return document.querySelector("[data-goal-bar]")!.parentElement as HTMLElement
  }

  it("names each panel as stored, not by goal order: Panel 4 then Panel 2", async () => {
    const user = userEvent.setup()
    const g = cell([goal("a", "g4"), goal("b", "g2")], [group("g2", "Panel 2"), group("g4", "Panel 4")])
    expect(g.getAttribute("aria-label")).toContain("Panel 4 · Ha")
    expect(g.getAttribute("aria-label")).toContain("Panel 2 · Ha")
    expect(g.getAttribute("aria-label")).not.toContain("Panel 1")
    await user.hover(document.querySelector("[data-goal-bar]") as HTMLElement)
    expect(await screen.findByText("Panel 4 · Ha", { selector: "[data-slot=tooltip-content] *" }, { timeout: 2000 })).toBeTruthy()
  })

  it("keeps the stored name of a lone panel", () => {
    const g = cell([goal("a", "g4")], [group("g4", "Panel 4")])
    expect(g.getAttribute("aria-label")).toContain("Panel 4 · Ha")
  })
})
