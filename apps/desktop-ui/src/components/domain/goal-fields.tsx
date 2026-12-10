/**
 * Goal fields (L2-domain): one channel's goal as C7 settles it, an amount of
 * time or of frames with an optional quality bar ("count only frames with
 * FWHM ≤ x″"), the line that sums it up, and the per-channel editor of
 * template values. The amount says "Usable" only when the goal's bar counts
 * Usable frames only. A Project's goals (Add goal…,
 * Edit…), New Project and Settings › Goal templates all edit goals through
 * these, so a template edits exactly like a Project's goals. Channels come
 * from the band set (`GOAL_CHANNELS`) through "Add goal ▾", never free text
 * (D-W29); "From template ▸" in the same menu prefills the values, which stay
 * editable (D-W30).
 */
import { X } from "lucide-react"
import { useMessages } from "@/app/preferences"
import { ActionMenu, IconButton } from "@/components/app/actions"
import { Box } from "@/components/app/box"
import type { MenuItem } from "@/components/app/contracts"
import { FieldGroup, NumberField, SegmentedField } from "@/components/app/fields"
import type { GoalSpec, QualityCriterion } from "@/api/ipc"
import { formatCount, formatHours, numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

/** A goal's channel: a filter band, one-shot colour, or a dual-band filter. */
export type GoalChannel = "L" | "R" | "G" | "B" | "Ha" | "SII" | "OIII" | "OSC" | "Dual-band"

/** The channels a goal can name, in the order "Add goal ▾" offers them. */
export const GOAL_CHANNELS: readonly GoalChannel[] = ["L", "R", "G", "B", "Ha", "OIII", "SII", "OSC", "Dual-band"]

/** Which frames count toward a goal: Usable only, or Usable and no softer than a FWHM. */
export type QualityBar = { kind: "usable-only" } | { kind: "max-fwhm"; maxArcsec: number } | { kind: "usable-max-fwhm"; maxArcsec: number }

/** One channel's goal: time or frames, and the quality bar its frames meet. A null channel is the no-filter one (one-shot colour frames record no FILTER). */
export interface GoalTemplateValue {
  channel: GoalChannel | null
  integrationS: number | null
  frameCount: number | null
  qualityBar: QualityBar | null
}

/** A bar's FWHM limit in arcseconds; null when it counts every Usable frame. */
export function fwhmBar(bar: QualityBar | null): number | null {
  return bar && bar.kind !== "usable-only" ? bar.maxArcsec : null
}

/** The bar for a FWHM limit: none counts every Usable frame. */
export function qualityBarFor(maxArcsec: number | null): QualityBar {
  return maxArcsec === null ? { kind: "usable-only" } : { kind: "usable-max-fwhm", maxArcsec }
}

/** `bar` with its FWHM limit set to `maxArcsec`, keeping whether it counts Usable frames only. */
export function barWithFwhm(bar: QualityBar | null, maxArcsec: number | null): QualityBar | null {
  const usable = bar === null ? false : bar.kind !== "max-fwhm"
  if (maxArcsec === null) return usable ? { kind: "usable-only" } : null
  return usable ? { kind: "usable-max-fwhm", maxArcsec } : { kind: "max-fwhm", maxArcsec }
}

/** A goal's own quality criteria as its row's bar (PRJ-FR-03, D-W90). */
export function barOfCriteria(criteria: readonly QualityCriterion[]): QualityBar | null {
  const usable = criteria.some((c) => c.criterion === "usable_only")
  const fwhm = criteria.find((c) => c.criterion === "max_fwhm_median")
  const maxArcsec = fwhm?.criterion === "max_fwhm_median" ? fwhm.maxArcsec : null
  if (maxArcsec === null) return usable ? { kind: "usable-only" } : null
  return usable ? { kind: "usable-max-fwhm", maxArcsec } : { kind: "max-fwhm", maxArcsec }
}

/** A row's bar as the goal's own quality criteria, Usable-only first. */
export function criteriaOfBar(bar: QualityBar | null): QualityCriterion[] {
  if (bar === null) return []
  const fwhm: QualityCriterion[] = bar.kind === "usable-only" ? [] : [{ criterion: "max_fwhm_median", maxArcsec: bar.maxArcsec }]
  return bar.kind === "max-fwhm" ? fwhm : [{ criterion: "usable_only" }, ...fwhm]
}

/** `criteria` as a goal's `qualityBars` field: none is left out, as the library reads it. */
export const barsField = (criteria: readonly QualityCriterion[]): { qualityBars?: QualityCriterion[] } => (criteria.length > 0 ? { qualityBars: [...criteria] } : {})

/** A row's values as the goal a write sends, its own quality bar included. */
export function specOfValue(value: GoalTemplateValue): GoalSpec {
  const bars = barsField(criteriaOfBar(value.qualityBar))
  return value.integrationS !== null
    ? { kind: "integration", channel: value.channel, goalSeconds: value.integrationS, ...bars }
    : { kind: "frame_count", channel: value.channel, goalFrames: value.frameCount ?? 0, ...bars }
}

/** A goal as a row on `channel`, with the goal's own quality bar. */
export function valueOfSpec(spec: GoalSpec, channel: GoalChannel | null): GoalTemplateValue {
  return {
    channel,
    integrationS: spec.kind === "integration" ? spec.goalSeconds : null,
    frameCount: spec.kind === "frame_count" ? spec.goalFrames : null,
    qualityBar: barOfCriteria(spec.qualityBars ?? []),
  }
}

export interface GoalDraft {
  values: GoalTemplateValue[]
  kept: GoalSpec[]
}

export const NO_GOALS: GoalDraft = { values: [], kept: [] }

const isRowChannel = (value: string | null): value is GoalChannel | null => value === null || (GOAL_CHANNELS as readonly string[]).includes(value)

/** Goals as editor rows, one row per channel and unit, the no-filter channel included; a goal on a channel the editor doesn't offer, or a second one of the same kind on a channel, is kept apart. */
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

export type GoalKinds = Pick<GoalTemplateValue, "integrationS" | "frameCount" | "qualityBar">

export const DEFAULT_GOAL: GoalKinds = { integrationS: 10 * 3600, frameCount: null, qualityBar: null }

type Unit = "time" | "frames"

function unitOf(kinds: GoalKinds): Unit {
  return kinds.integrationS === null && kinds.frameCount !== null ? "frames" : "time"
}

/** "10 h · FWHM ≤ 2.5″", "120 frames"; "Not set" without an amount. */
export function kindsLine(m: Messages, goal: GoalKinds): string {
  const amount = goal.integrationS !== null ? formatHours(goal.integrationS) : goal.frameCount !== null ? m.project_frames_count({ count: goal.frameCount, n: formatCount(goal.frameCount) }) : null
  const limit = fwhmBar(goal.qualityBar)
  const bar = limit !== null ? m.domain_quality_max_fwhm({ arcsec: numberText(limit) }) : null
  return [amount, bar].filter((part): part is string => part !== null).join(" · ") || m.status_not_set()
}

/** A goal counts time or frames (C7): without an amount it measures nothing. */
export function goalKindsError(m: Messages, kinds: GoalKinds): string | undefined {
  return kinds.integrationS === null && kinds.frameCount === null ? m.goal_hours_or_frames() : undefined
}

/** Counts (time or frames), the amount and, unless `withFwhm` is false, the FWHM limit: side by side in a FieldGroup, one per row in a dialog. */
export function GoalKindsFields({ value, onChange, withFwhm = true }: { value: GoalKinds; onChange: (patch: Partial<GoalKinds>) => void; withFwhm?: boolean }) {
  const m = useMessages()
  const unit = unitOf(value)
  const usable = value.qualityBar !== null && value.qualityBar.kind !== "max-fwhm"
  const switchTo = (next: Unit) => {
    if (next === unit) return
    // The amount keeps its number: 10 h becomes 10 frames, and back.
    if (next === "frames") onChange({ frameCount: value.integrationS === null ? null : Math.round(value.integrationS / 3600), integrationS: null })
    else onChange({ integrationS: value.frameCount === null ? null : value.frameCount * 3600, frameCount: null })
  }
  return (
    <>
      <SegmentedField
        label={m.goal_counts()}
        value={unit}
        onChange={switchTo}
        options={[
          { value: "time", label: m.goal_unit_time() },
          { value: "frames", label: m.goal_frames() },
        ]}
      />
      {unit === "time" ? (
        <NumberField
          label={usable ? m.goal_usable_hours() : m.goal_hours()}
          min={0}
          step={0.5}
          value={value.integrationS === null ? null : value.integrationS / 3600}
          onChange={(hours) => onChange({ integrationS: hours === null ? null : Math.round(hours * 3600) })}
          error={goalKindsError(m, value)}
        />
      ) : (
        <NumberField label={usable ? m.goal_usable_frames() : m.goal_frames()} min={0} step={1} value={value.frameCount} onChange={(frames) => onChange({ frameCount: frames === null ? null : Math.round(frames) })} error={goalKindsError(m, value)} />
      )}
      {withFwhm ? <NumberField label={m.goal_fwhm_max()} min={0.5} step={0.1} value={fwhmBar(value.qualityBar)} onChange={(limit) => onChange({ qualityBar: barWithFwhm(value.qualityBar, limit) })} /> : null}
    </>
  )
}

export interface GoalTemplateChoice {
  id: string
  label: string
}

/**
 * Template values: one FieldGroup per channel with its goal kinds and a
 * Remove. "Add goal ▾" offers the channels the rigs capture (every channel
 * without rigs) and, with `templates`, "From template ▸", whose values
 * replace the rows. Each row carries its own FWHM limit: the quality bar
 * belongs to the goal (PRJ-FR-03, D-W90).
 */
export function GoalValuesEditor({
  values,
  channels,
  onChange,
  templates,
}: {
  values: GoalTemplateValue[]
  channels: GoalChannel[]
  onChange: (next: GoalTemplateValue[]) => void
  templates?: { items: GoalTemplateChoice[]; apply: (id: string) => void }
}) {
  const m = useMessages()
  const offered = (channels.length > 0 ? channels : GOAL_CHANNELS).filter((c) => !values.some((v) => v.channel === c))
  const menu: MenuItem[] = [
    ...offered.map((channel) => ({ id: `add-goal-${channel}`, label: channel, run: () => onChange([...values, { channel, ...DEFAULT_GOAL }]) })),
    ...(templates && templates.items.length > 0
      ? [{ separator: true } as const, { submenu: m.goal_from_template(), items: templates.items.map((t) => ({ id: `template-${t.id}`, label: t.label, run: () => templates.apply(t.id) })) }]
      : []),
  ]
  // By position: one channel can carry two goals (hours and frames).
  const edit = (index: number, patch: Partial<GoalKinds>) => onChange(values.map((v, i) => (i === index ? { ...v, ...patch } : v)))
  return (
    <Box title={m.project_goals_title()} count={values.length} actions={<ActionMenu label={m.goal_add()} items={menu} />}>
      {values.length === 0
        ? m.projects_no_goals()
        : values.map((value, index) => {
            const named = value.channel ?? m.palette_session_no_filter()
            // Two goals on one channel (hours and frames) are told apart by their unit.
            const twin = values.some((other, i) => i !== index && other.channel === value.channel)
            const channel = !twin ? named : unitOf(value) === "frames" ? m.project_goals_keep_frames({ channel: named }) : m.project_goals_keep_hours({ channel: named })
            return (
              <FieldGroup
                key={`${channel}-${index}`}
                label={m.goal_channel_goal({ channel })}
                action={<IconButton label={m.goal_remove_goal({ channel })} icon={X} onClick={() => onChange(values.filter((_, i) => i !== index))} />}
              >
                <GoalKindsFields value={value} onChange={(patch) => edit(index, patch)} />
              </FieldGroup>
            )
          })}
    </Box>
  )
}
