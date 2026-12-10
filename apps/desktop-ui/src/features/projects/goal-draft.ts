/**
 * A Project's goals as the goal editor holds them, and back: one row per
 * channel and unit (time or frames), the no-filter channel of one-shot colour
 * included, and the goals the editor can't edit kept as they were
 * (PRJ-FR-03/04). Each row carries its own quality bar: the bar belongs to
 * the goal, not to its subject (D-W90).
 */
import type { GoalInput, GoalSpec, GoalTemplate, ProjectGoal } from "@/api/ipc"
import { barsField, GOAL_CHANNELS, type GoalChannel, type GoalTemplateValue, specOfValue, valueOfSpec } from "@/components/domain/goal-fields"

export interface GoalDraft {
  values: GoalTemplateValue[]
  kept: GoalSpec[]
}

export const NO_GOALS: GoalDraft = { values: [], kept: [] }

const isRowChannel = (value: string | null): value is GoalChannel | null => value === null || (GOAL_CHANNELS as readonly string[]).includes(value)

/** A template's goals as editor rows; a goal on a channel the editor doesn't offer, or a second one of the same kind on a channel, is kept apart. */
export const draftOf = (template: GoalTemplate): GoalDraft => draftOfSpecs(template.goals)

/** Goals as editor rows, as `draftOf` reads a template's. */
export function draftOfSpecs(goals: readonly GoalSpec[]): GoalDraft {
  const values: GoalTemplateValue[] = []
  const kept: GoalSpec[] = []
  for (const goal of goals) {
    const channel = goal.channel
    // Ha hours and Ha frames are two goals, so each gets a row; only a repeat of the same kind on a channel is kept apart.
    const frames = goal.kind === "frame_count"
    if (!isRowChannel(channel) || values.some((v) => v.channel === channel && (v.frameCount !== null) === frames)) {
      kept.push(goal)
      continue
    }
    values.push(valueOfSpec(goal, channel))
  }
  return { values, kept }
}

/** The goals of a draft: one per row, each with its own quality bar, then the kept ones. */
export function specsOf(draft: GoalDraft): GoalSpec[] {
  return [...draft.values.map(specOfValue), ...draft.kept]
}

/** A stored goal without its id and scope, as a write sends it back. */
export function specOf(goal: ProjectGoal): GoalSpec {
  const bars = barsField(goal.qualityBars ?? [])
  if (goal.kind === "integration") return { kind: "integration", channel: goal.channel, goalSeconds: goal.goalSeconds, ...bars }
  return { kind: "frame_count", channel: goal.channel, goalFrames: goal.goalFrames, ...bars }
}

/** The draft's goals for each subject Target, in subject order. */
export function goalInputsOf(draft: GoalDraft, targetIds: readonly string[]): GoalInput[] {
  const specs = specsOf(draft)
  return targetIds.flatMap((targetId) => specs.map((spec): GoalInput => ({ targetId, ...spec })))
}
