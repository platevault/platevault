/**
 * A Project's goals as the goal editor holds them, and back: one row per
 * channel and unit (time or frames), the no-filter channel of one-shot colour
 * included, the goals the editor can't edit kept as they were, and the one
 * quality bar with its FWHM limit (PRJ-FR-03/04). The library applies a
 * subject's quality bar to all its goals, so the draft holds one limit for
 * every row rather than one per row.
 */
import type { GoalInput, GoalSpec, GoalTemplate, ProjectGoal, QualityCriterion } from "@/api/ipc"
import { GOAL_CHANNELS, type GoalChannel, type GoalTemplateValue } from "@/components/domain/goal-fields"

export interface GoalDraft {
  values: GoalTemplateValue[]
  kept: GoalSpec[]
  /** The template's quality bars as they came, one per criterion. */
  bars: QualityCriterion[]
  /** The one FWHM limit for every row; null counts every Usable frame. */
  maxArcsec: number | null
}

export const NO_GOALS: GoalDraft = { values: [], kept: [], bars: [], maxArcsec: null }

const isRowChannel = (value: string | null): value is GoalChannel | null => value === null || (GOAL_CHANNELS as readonly string[]).includes(value)

/** A template's goals as editor rows; a goal on a channel the editor doesn't offer, or a second one of the same kind on a channel, is kept apart. */
export const draftOf = (template: GoalTemplate): GoalDraft => draftOfSpecs(template.goals)

/** Goals as editor rows, as `draftOf` reads a template's. */
export function draftOfSpecs(goals: readonly GoalSpec[]): GoalDraft {
  const bars = goals.flatMap((g) => (g.kind === "quality_bar" ? [g.criterion] : []))
  const values: GoalTemplateValue[] = []
  const kept: GoalSpec[] = []
  for (const goal of goals) {
    if (goal.kind === "quality_bar") continue
    const channel = goal.channel
    // Ha hours and Ha frames are two goals, so each gets a row; only a repeat of the same kind on a channel is kept apart.
    const frames = goal.kind === "frame_count"
    if (!isRowChannel(channel) || values.some((v) => v.channel === channel && (v.frameCount !== null) === frames)) {
      kept.push(goal)
      continue
    }
    values.push({ channel, integrationS: goal.kind === "integration" ? goal.goalSeconds : null, frameCount: goal.kind === "frame_count" ? goal.goalFrames : null, qualityBar: null })
  }
  const fwhm = bars.find((c) => c.criterion === "max_fwhm_median")
  return { values, kept, bars, maxArcsec: fwhm?.criterion === "max_fwhm_median" ? fwhm.maxArcsec : null }
}

/**
 * The goals of a draft: one per row, the kept ones, then the quality bars.
 * With rows, every bar other than FWHM passes through untouched and the FWHM
 * bar is the draft's limit (a cleared limit is gone); without rows, the
 * template's bars stay as they were.
 */
export function specsOf(draft: GoalDraft): GoalSpec[] {
  const goals: GoalSpec[] = draft.values.map((v) =>
    v.integrationS !== null ? { kind: "integration", channel: v.channel, goalSeconds: v.integrationS } : { kind: "frame_count", channel: v.channel, goalFrames: v.frameCount ?? 0 },
  )
  const others = draft.bars.filter((c) => c.criterion !== "max_fwhm_median")
  const edited: QualityCriterion[] = draft.maxArcsec !== null ? [...others, { criterion: "max_fwhm_median", maxArcsec: draft.maxArcsec }] : others
  const criteria = draft.values.length > 0 ? edited : draft.bars
  return [...goals, ...draft.kept, ...criteria.map((criterion) => ({ kind: "quality_bar" as const, criterion }))]
}

/** A stored goal without its id and scope, as a write sends it back. */
export function specOf(goal: ProjectGoal): GoalSpec {
  if (goal.kind === "integration") return { kind: "integration", channel: goal.channel, goalSeconds: goal.goalSeconds }
  if (goal.kind === "frame_count") return { kind: "frame_count", channel: goal.channel, goalFrames: goal.goalFrames }
  return { kind: "quality_bar", criterion: goal.criterion }
}

/** The draft's goals for each subject Target, in subject order. */
export function goalInputsOf(draft: GoalDraft, targetIds: readonly string[]): GoalInput[] {
  const specs = specsOf(draft)
  return targetIds.flatMap((targetId) => specs.map((spec): GoalInput => ({ targetId, ...spec })))
}
