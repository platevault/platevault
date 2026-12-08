import { describe, expect, it } from "vitest"
import type { NextAction } from "@/api/ipc"
import { OPEN_WORK_SAMPLES } from "@/app/catalogue/fixtures/open-work"
import { barSplit, goalAmount, PIP_STATE_CLASS, pipStates, STAGE_COLOR, STAGES, type Stage, stageOf, summariseGoals, waitsOf } from "./open-work"

const WAIT_CAL = { kind: "suggestion_needs_calibration", sessionId: "s1" } as const
const WAIT_APPLY = { kind: "apply_not_finished", operationId: "op1", outcome: "failed" } as never
const WAIT_VIEW = { kind: "previous_view_holds", files: 3 } as const
const review: NextAction = { kind: "review_new_frames", frames: 4 } as never

describe("stageOf", () => {
  it.each<[string, number, NextAction, Stage]>([
    ["no goals, whatever is next", 0, { kind: "open_view" }, "goals"],
    ["new frames to review", 2, review, "review"],
    ["waits on calibration", 2, { kind: "waits_on_user", step: "sessions", waits: [WAIT_CAL] }, "calibrate"],
    ["waits on an unfinished Apply", 2, { kind: "waits_on_user", step: "view", waits: [WAIT_APPLY] }, "apply"],
    ["waits on an old View", 2, { kind: "waits_on_user", step: "view", waits: [WAIT_VIEW] }, "process"],
    ["the first wait decides", 2, { kind: "waits_on_user", step: "view", waits: [WAIT_CAL, WAIT_VIEW] }, "calibrate"],
    ["waits with no named wait, at View", 2, { kind: "waits_on_user", step: "view", waits: [] }, "process"],
    ["waits with no named wait, at Sessions", 2, { kind: "waits_on_user", step: "sessions", waits: [] }, "apply"],
    ["plan tonight still collects frames", 2, { kind: "plan_tonight", targetIds: ["t1"] }, "goals"],
    ["changes to apply", 2, { kind: "apply_changes", changes: 3 }, "apply"],
    ["sessions to add before the first Apply", 2, { kind: "add_sessions" }, "apply"],
    ["the View exists", 2, { kind: "open_view" }, "process"],
  ])("%s", (_name, goals, next, stage) => {
    expect(stageOf(goals, next)).toBe(stage)
  })
})

describe("pip states and colours", () => {
  it.each(STAGES)("%s: earlier stages are done, it is current, later ones come after", (stage) => {
    const at = STAGES.indexOf(stage)
    expect(pipStates(stage).map((p) => p.state)).toEqual(STAGES.map((_, i) => (i < at ? "done" : i === at ? "current" : "later")))
  })

  it("gives every stage its own chart token, the same in every row", () => {
    expect(new Set(Object.values(STAGE_COLOR)).size).toBe(STAGES.length)
    expect(Object.values(STAGE_COLOR)).toEqual(["var(--chart-1)", "var(--chart-2)", "var(--chart-3)", "var(--chart-4)", "var(--chart-5)"])
    expect(pipStates("review").map((p) => p.stage)).toEqual(pipStates("process").map((p) => p.stage))
  })

  it("reads state without colour: done and current are filled, later is not; only current has a ring", () => {
    expect(PIP_STATE_CLASS.done).toContain("bg-(--pip)")
    expect(PIP_STATE_CLASS.current).toContain("bg-(--pip)")
    expect(PIP_STATE_CLASS.current).toContain("ring-2")
    expect(PIP_STATE_CLASS.later).toContain("bg-transparent")
    expect(PIP_STATE_CLASS.later).not.toContain("bg-(--pip)")
    expect(PIP_STATE_CLASS.done).not.toContain("ring-")
    expect(PIP_STATE_CLASS.later).not.toContain("ring-")
  })
})

describe("goals", () => {
  const [, hours, frames, several] = OPEN_WORK_SAMPLES.map((s) => s.project)

  it("reads an integration goal in time and a frame-count goal in frames", () => {
    expect(goalAmount(hours!.goals[0]!)).toMatchObject({ unit: "time", target: 36000, inProject: 23040, waiting: 4320 })
    expect(goalAmount(frames!.goals[0]!)).toMatchObject({ unit: "frames", target: 120, inProject: 80, waiting: 15 })
  })

  it("has no amount for a quality bar", () => {
    const bar = { ...hours!.goals[0]!, goal: { id: "q", subjectId: "s-1", kind: "quality_bar", criterion: {} } } as never
    expect(goalAmount(bar)).toBeNull()
  })

  it("never reads waiting below zero", () => {
    const g = structuredClone(hours!.goals[0]!)
    g.captured.seconds = 100
    expect(goalAmount(g)!.waiting).toBe(0)
  })

  it("shows the least-met goal of several, with how many are met", () => {
    const sum = summariseGoals(several!.goals)
    expect(sum.least?.id).toBe("g4")
    expect([sum.met, sum.goals.length]).toEqual([1, 2])
  })

  it("has no least goal without goals", () => {
    expect(summariseGoals([]).least).toBeNull()
  })

  it("splits the bar into in project and waiting, which together never pass the goal", () => {
    expect(barSplit({ id: "a", unit: "time", channel: null, target: 100, inProject: 64, waiting: 12, met: false })).toEqual({ inProject: 64, waiting: 12 })
    expect(barSplit({ id: "a", unit: "time", channel: null, target: 100, inProject: 90, waiting: 30, met: false })).toEqual({ inProject: 90, waiting: 10 })
    expect(barSplit({ id: "a", unit: "frames", channel: null, target: 100, inProject: 150, waiting: 5, met: true })).toEqual({ inProject: 100, waiting: 0 })
  })
})

describe("waitsOf", () => {
  it("lists the waits of a waits-on-user action and none otherwise", () => {
    expect(waitsOf({ kind: "waits_on_user", step: "view", waits: [WAIT_CAL, WAIT_VIEW] })).toHaveLength(2)
    expect(waitsOf({ kind: "open_view" })).toEqual([])
  })
})
