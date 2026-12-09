/**
 * A Project's goals as the goal editor holds them, and back: one row per
 * channel (time or frames), the no-filter channel of one-shot colour
 * included, the goals the editor can't edit kept as they were, and the one
 * quality bar with its FWHM limit (PRJ-FR-03/04). The library applies a
 * subject's quality bar to all its goals, so the draft holds one limit for
 * every row rather than one per row.
 */
import type { GoalInput, GoalSpec, GoalTemplate, QualityCriterion } from "@/api/ipc"
import { GOAL_CHANNELS, type GoalChannel, type GoalTemplateValue } from "@/components/domain/goal-fields"

export interface GoalDraft {
  values: GoalTemplateValue[]
  kept: GoalSpec[]
  /** The template's quality bar as it came, if it had one. */
  bar: QualityCriterion | null
  /** The one FWHM limit for every row; null counts every Usable frame. */
  maxArcsec: number | null
}

export const NO_GOALS: GoalDraft = { values: [], kept: [], bar: null, maxArcsec: null }

const isRowChannel = (value: string | null): value is GoalChannel | null => value === null || (GOAL_CHANNELS as readonly string[]).includes(value)

/** A template's goals as editor rows; a goal on a channel the editor doesn't offer, or a second one on a channel, is kept apart. */
export function draftOf(template: GoalTemplate): GoalDraft {
  const bar = template.goals.find((g): g is Extract<GoalSpec, { kind: "quality_bar" }> => g.kind === "quality_bar")
  const values: GoalTemplateValue[] = []
  const kept: GoalSpec[] = []
  for (const goal of template.goals) {
    if (goal.kind === "quality_bar") continue
    const channel = goal.channel
    if (!isRowChannel(channel) || values.some((v) => v.channel === channel)) {
      kept.push(goal)
      continue
    }
    values.push({ channel, integrationS: goal.kind === "integration" ? goal.goalSeconds : null, frameCount: goal.kind === "frame_count" ? goal.goalFrames : null, qualityBar: null })
  }
  const maxArcsec = bar?.criterion.criterion === "max_fwhm_median" ? bar.criterion.maxArcsec : null
  return { values, kept, bar: bar?.criterion ?? null, maxArcsec }
}

/**
 * The goals of a draft: one per row, the kept ones, then the quality bar.
 * With rows, the bar is the draft's FWHM limit; without one, the template's
 * bar stays only if it set no limit (a cleared limit is gone), and a draft
 * that had no bar gets none.
 */
export function specsOf(draft: GoalDraft): GoalSpec[] {
  const goals: GoalSpec[] = draft.values.map((v) =>
    v.integrationS !== null ? { kind: "integration", channel: v.channel, goalSeconds: v.integrationS } : { kind: "frame_count", channel: v.channel, goalFrames: v.frameCount ?? 0 },
  )
  const unlimited = draft.bar?.criterion === "max_fwhm_median" ? null : draft.bar
  const edited: QualityCriterion | null = draft.maxArcsec !== null ? { criterion: "max_fwhm_median", maxArcsec: draft.maxArcsec } : unlimited
  const criterion = draft.values.length > 0 ? edited : draft.bar
  return [...goals, ...draft.kept, ...(criterion ? [{ kind: "quality_bar" as const, criterion }] : [])]
}

/** The draft's goals for each subject Target, in subject order. */
export function goalInputsOf(draft: GoalDraft, targetIds: readonly string[]): GoalInput[] {
  const specs = specsOf(draft)
  return targetIds.flatMap((targetId) => specs.map((spec): GoalInput => ({ targetId, ...spec })))
}
