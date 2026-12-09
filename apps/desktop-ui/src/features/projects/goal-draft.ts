/**
 * A Project's goals as the goal editor holds them, and back: one row per
 * channel (time or frames) with its FWHM limit, the goals the editor can't
 * edit kept as they were, and the one quality bar (PRJ-FR-03/04). Settings ›
 * Goal templates reads a template the same way.
 */
import type { GoalInput, GoalSpec, GoalTemplate, QualityCriterion } from "@/api/ipc"
import { fwhmBar, GOAL_CHANNELS, type GoalChannel, type GoalTemplateValue, qualityBarFor } from "@/components/domain/goal-fields"

export interface GoalDraft {
  values: GoalTemplateValue[]
  kept: GoalSpec[]
  bar: QualityCriterion | null
}

export const NO_GOALS: GoalDraft = { values: [], kept: [], bar: null }

const isChannel = (value: string | null): value is GoalChannel => value !== null && (GOAL_CHANNELS as readonly string[]).includes(value)

/** A template's goals as editor rows; a goal without a band channel, or a second one on a channel, is kept apart. */
export function draftOf(template: GoalTemplate): GoalDraft {
  const bar = template.goals.find((g): g is Extract<GoalSpec, { kind: "quality_bar" }> => g.kind === "quality_bar")
  const fwhm = bar?.criterion.criterion === "max_fwhm_median" ? bar.criterion.maxArcsec : null
  const values: GoalTemplateValue[] = []
  const kept: GoalSpec[] = []
  for (const goal of template.goals) {
    if (goal.kind === "quality_bar") continue
    if (!isChannel(goal.channel) || values.some((v) => v.channel === goal.channel)) {
      kept.push(goal)
      continue
    }
    values.push({ channel: goal.channel, integrationS: goal.kind === "integration" ? goal.goalSeconds : null, frameCount: goal.kind === "frame_count" ? goal.goalFrames : null, qualityBar: qualityBarFor(fwhm) })
  }
  return { values, kept, bar: bar?.criterion ?? null }
}

/** The goals of a draft: one per row, the kept ones, then the quality bar (the rows' FWHM limit while there are rows). */
export function specsOf(draft: GoalDraft): GoalSpec[] {
  const goals: GoalSpec[] = draft.values.map((v) =>
    v.integrationS !== null ? { kind: "integration", channel: v.channel, goalSeconds: v.integrationS } : { kind: "frame_count", channel: v.channel, goalFrames: v.frameCount ?? 0 },
  )
  const maxArcsec = draft.values.map((v) => fwhmBar(v.qualityBar)).find((limit) => limit !== null) ?? null
  const edited: QualityCriterion = maxArcsec !== null ? { criterion: "max_fwhm_median", maxArcsec } : { criterion: "usable_only" }
  const criterion = draft.values.length > 0 ? edited : draft.bar
  return [...goals, ...draft.kept, ...(criterion ? [{ kind: "quality_bar" as const, criterion }] : [])]
}

/** The draft's goals for each subject Target, in subject order. */
export function goalInputsOf(draft: GoalDraft, targetIds: readonly string[]): GoalInput[] {
  const specs = specsOf(draft)
  return targetIds.flatMap((targetId) => specs.map((spec): GoalInput => ({ targetId, ...spec })))
}
