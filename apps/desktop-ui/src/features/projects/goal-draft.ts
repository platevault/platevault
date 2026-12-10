/**
 * A Project's goals as the goal editor holds them, and back: one row per
 * channel and unit (time or frames), the no-filter channel of one-shot colour
 * included, and the goals the editor can't edit kept as they were
 * (PRJ-FR-03/04). Each row carries its own quality bar: the bar belongs to
 * the goal, not to its subject (D-W90).
 */
import type { GoalInput, GoalSpec, GoalTemplate, ProjectGoal } from "@/api/ipc"
import { barsField, draftOfSpecs, type GoalDraft, specsOf } from "@/components/domain/goal-fields"

/** A template's goals as editor rows; a goal on a channel the editor doesn't offer, or a second one of the same kind on a channel, is kept apart. */
export const draftOf = (template: GoalTemplate): GoalDraft => draftOfSpecs(template.goals)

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
