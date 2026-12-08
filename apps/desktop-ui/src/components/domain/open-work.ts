/**
 * What Home's Open work table derives from a HomeProject's own data: the stage
 * a Project stands at, what it waits on and how far its goals are. Pure
 * functions, so the table only draws what they return (astro_plan-2103z).
 */
import type { GoalProgress, NextAction, ProjectWait } from "@/api/ipc"

export const STAGES = ["goals", "review", "calibrate", "apply", "process"] as const
export type Stage = (typeof STAGES)[number]

/**
 * The stage a Project is at: no goals sets Goals; else the Next action says. A wait names its own stage (the first
 * wait, in rule order); a wait-free "waits on user" falls back to its step. Plan tonight is still collecting
 * frames for unmet goals, so it reads Goals.
 *
 * shortcut: the Next action is the only signal, so a Project whose Next action is rule 4 never reads Calibrate;
 * upgrade when the library reports the stage itself.
 */
export function stageOf(goalCount: number, next: NextAction): Stage {
  if (goalCount === 0) return "goals"
  switch (next.kind) {
    case "review_new_frames":
      return "review"
    case "waits_on_user": {
      const first = next.waits[0]
      if (first) return first.kind === "suggestion_needs_calibration" ? "calibrate" : first.kind === "apply_not_finished" ? "apply" : "process"
      return next.step === "view" ? "process" : "apply"
    }
    case "plan_tonight":
      return "goals"
    case "apply_changes":
    case "add_sessions":
      return "apply"
    case "open_view":
      return "process"
  }
}

/** A pip's state read from the Project's stage: earlier stages are done, its own is current, the rest come later. */
export type PipState = "done" | "current" | "later"

export function pipStates(current: Stage): { stage: Stage; state: PipState }[] {
  const at = STAGES.indexOf(current)
  return STAGES.map((stage, i) => ({ stage, state: i < at ? "done" : i === at ? "current" : "later" }))
}

/** Each stage's own theme chart token, the same in every row. The state never rides on colour: see PIP_STATE_CLASS. */
export const STAGE_COLOR: Record<Stage, string> = {
  goals: "var(--chart-1)",
  review: "var(--chart-2)",
  calibrate: "var(--chart-3)",
  apply: "var(--chart-4)",
  process: "var(--chart-5)",
}

/**
 * How each state shows without colour: done is filled, current is filled with a ring around it, later is an outline
 * with no fill. The ring and outline use the text colour, which keeps its contrast on the card where the chart
 * tokens alone do not.
 */
export const PIP_STATE_CLASS: Record<PipState, string> = {
  done: "border-foreground/80 bg-(--pip)",
  current: "border-foreground bg-(--pip) ring-2 ring-foreground ring-offset-1 ring-offset-card",
  later: "border-foreground/80 bg-transparent",
}

/** The waits a Project shows, in rule order: only a "waits on user" Next action has any. */
export function waitsOf(next: NextAction): ProjectWait[] {
  return next.kind === "waits_on_user" ? next.waits : []
}

export type GoalUnit = "time" | "frames"

/** One goal read in its own unit: seconds for an integration goal, frames for a frame-count goal. */
export interface GoalAmount {
  id: string
  unit: GoalUnit
  channel: string | null
  target: number
  inProject: number
  /** Captured and not in project (never negative). */
  waiting: number
  met: boolean
}

/** A quality bar has no amount of its own, so it has none here. */
export function goalAmount(g: GoalProgress): GoalAmount | null {
  const goal = g.goal
  if (goal.kind === "quality_bar") return null
  const time = goal.kind === "integration"
  const inProject = time ? (g.inProject.seconds ?? 0) : g.inProject.frames
  const captured = time ? (g.captured.seconds ?? 0) : g.captured.frames
  return { id: goal.id, unit: time ? "time" : "frames", channel: goal.channel, target: time ? goal.goalSeconds : goal.goalFrames, inProject, waiting: Math.max(0, captured - inProject), met: g.met }
}

const reached = (a: GoalAmount) => (a.target > 0 ? a.inProject / a.target : 1)

export interface GoalsSummary {
  goals: GoalAmount[]
  /** The goal furthest from met, the first of equals. */
  least: GoalAmount | null
  met: number
}

export function summariseGoals(progress: GoalProgress[]): GoalsSummary {
  const goals = progress.flatMap((g) => goalAmount(g) ?? [])
  const least = goals.reduce<GoalAmount | null>((low, g) => (low === null || reached(g) < reached(low) ? g : low), null)
  return { goals, least, met: goals.filter((g) => g.met).length }
}

/** The bar's two segments as percentages of the goal: in project, then waiting, which together never pass the goal. */
export function barSplit(a: GoalAmount): { inProject: number; waiting: number } {
  if (a.target <= 0) return { inProject: 100, waiting: 0 }
  const inProject = Math.min(a.inProject, a.target)
  const waiting = Math.min(a.waiting, a.target - inProject)
  return { inProject: (inProject / a.target) * 100, waiting: (waiting / a.target) * 100 }
}
