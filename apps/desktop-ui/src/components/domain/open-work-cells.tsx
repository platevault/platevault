/**
 * The cells of Home's Open work table: stage pips, goal bar, project name and
 * waits. What they show is derived in `open-work.ts`; these only draw it.
 */
import { useQuery } from "@tanstack/react-query"
import { type CSSProperties, useId } from "react"
import { libraryQuery } from "@/api/query"
import type { HomeProject, ProjectWait } from "@/api/ipc"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import { formatCount, formatHours, formatList } from "@/lib/format"
import { useMessages } from "@/app/preferences"
import type { Messages } from "@/lib/i18n"
import { cn } from "@/lib/utils"
import { barSplit, type GoalAmount, PIP_STATE_CLASS, pipStates, STAGE_COLOR, STAGES, type Stage, stageOf, summariseGoals } from "./open-work"

const EMPTY = "–"

/**
 * The stored name of each of a Project's panel groups, read from its
 * `project_inputs`: Home's goals carry group ids, not names. Read only when a
 * goal has a group, and until it lands the goals show the channel alone.
 */
function usePanelNames(project: HomeProject): Map<string, { name: string; panel: boolean }> {
  const grouped = project.goals.some((g) => g.goal.groupId)
  const inputs = useQuery({ ...libraryQuery("projectInputs", project.project.id), enabled: grouped })
  return new Map((inputs.data?.desired.groups ?? []).map((g) => [g.id, { name: g.name, panel: g.panel }]))
}

/**
 * Each goal's label: its channel, led by the group's stored name when the goals
 * belong to more than one group or to a panel, so a mosaic's panels do not read
 * as repeats and never carry a number the Project does not.
 */
function goalLabels(m: Messages, project: HomeProject, groups: Map<string, { name: string; panel: boolean }>): Map<string, string> {
  const ids = new Set(project.goals.flatMap((g) => (g.goal.groupId ? [g.goal.groupId] : [])))
  return new Map(
    project.goals.map((g) => {
      const channel = g.goal.channel ?? m.palette_session_no_filter()
      const group = g.goal.groupId ? groups.get(g.goal.groupId) : undefined
      return [g.goal.id, group && (ids.size > 1 || group.panel) ? `${group.name} · ${channel}` : channel]
    }),
  )
}

export function stageName(m: Messages, stage: Stage): string {
  const names: Record<Stage, () => string> = { goals: m.home_stage_goals, review: m.home_stage_review, calibrate: m.home_stage_calibrate, apply: m.home_stage_apply, process: m.home_stage_process }
  return names[stage]()
}

/** Five equal pips in a fixed grid with the stage's name under them, so pips and label sit in the same place in every row. Hover or focus shows the goals. */
export function StageCell({ project }: { project: HomeProject }) {
  const m = useMessages()
  const stage = stageOf(project.goals.length, project.next)
  const name = stageName(m, stage)
  const { goals } = summariseGoals(project.goals)
  const labels = goalLabels(m, project, usePanelNames(project))
  const descId = useId()
  const body = (
    <div className="flex flex-col gap-1" data-stage={stage}>
      <span className="sr-only">{m.home_stage_position({ n: STAGES.indexOf(stage) + 1, total: STAGES.length, stage: name })}</span>
      <div aria-hidden="true" className="grid grid-cols-[repeat(5,0.75rem)] gap-x-1.5 py-0.5">
        {pipStates(stage).map((pip) => (
          <span key={pip.stage} data-pip={pip.stage} data-state={pip.state} className={cn("size-3 rounded-full border", PIP_STATE_CLASS[pip.state])} style={{ "--pip": STAGE_COLOR[pip.stage] } as CSSProperties} />
        ))}
      </div>
      <span aria-hidden="true" className="text-xs text-muted-foreground">
        {name}
      </span>
    </div>
  )
  if (goals.length === 0) return body
  return (
    <>
      <Tooltip>
        <TooltipTrigger render={<div tabIndex={0} className={FOCUS_RING} aria-describedby={descId} />}>{body}</TooltipTrigger>
        <TooltipContent side="bottom">
          <GoalsTip goals={goals} labels={labels} />
        </TooltipContent>
      </Tooltip>
      {/* A sibling, not a child: inside the trigger the goals would join the accessible name. */}
      <span id={descId} className="sr-only">
        {goals.map((g) => `${labels.get(g.id)}: ${m.home_goal_tip_target()} ${amountText(m, g.unit, g.target)}, ${m.home_goal_tip_done()} ${amountText(m, g.unit, g.inProject)}`).join("; ")}
      </span>
    </>
  )
}

const FOCUS_RING = "w-fit rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"

/** Each goal's channel, target and amount so far, as a label/value table. */
function GoalsTip({ goals, labels }: { goals: GoalAmount[]; labels: Map<string, string> }) {
  const m = useMessages()
  return (
    <table className="tabular-nums">
      <thead>
        <tr className="text-left font-medium">
          <th className="pr-3">{m.home_goal_tip_channel()}</th>
          <th className="pr-3">{m.home_goal_tip_target()}</th>
          <th>{m.home_goal_tip_done()}</th>
        </tr>
      </thead>
      <tbody>
        {goals.map((g) => (
          <tr key={g.id}>
            <td className="pr-3">{labels.get(g.id)}</td>
            <td className="pr-3">{amountText(m, g.unit, g.target)}</td>
            <td>{amountText(m, g.unit, g.inProject)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}

/** An amount in the goal's own unit: time for an integration goal, frames for a frame-count goal. */
function amountText(m: Messages, unit: GoalAmount["unit"], value: number): string {
  return unit === "time" ? formatHours(value) : m.project_frames_count({ count: value, n: formatCount(value) })
}

/** "6h24 / 10h · +1h12 waiting", in the goal's unit (frames: "12 / 40 frames"); the unit reads once, on the target. */
function goalText(m: Messages, g: GoalAmount): string {
  const done = g.unit === "time" ? formatHours(g.inProject) : formatCount(g.inProject)
  const parts = [m.home_goal_progress({ done, target: amountText(m, g.unit, g.target) })]
  if (g.waiting > 0) parts.push(m.home_goal_waiting({ amount: amountText(m, g.unit, g.waiting) }))
  return parts.join(" · ")
}

export function GoalsCell({ project }: { project: HomeProject }) {
  const m = useMessages()
  const panels = usePanelNames(project)
  const { goals, least, met } = summariseGoals(project.goals)
  if (!least) return <span className="text-muted-foreground">{m.home_goals_none()}</span>
  const split = barSplit(least)
  const labels = goalLabels(m, project, panels)
  const several = goals.length > 1
  const label = [goalText(m, least), ...(several ? [m.home_goal_met_of({ met: formatCount(met), total: formatCount(goals.length) })] : [])].join(" · ")
  const every = goals.map((g) => m.home_goal_line({ channel: labels.get(g.id) ?? "", text: goalText(m, g) }))
  const name = every.join("; ") + (several ? `; ${m.home_goal_met_of({ met: formatCount(met), total: formatCount(goals.length) })}` : "")
  const body = (
    <div className="flex min-w-0 flex-col gap-1" data-goal-bar="">
      <div aria-hidden="true" className="flex h-1.5 w-full overflow-hidden rounded-full bg-muted ring-1 ring-inset ring-border">
        <span data-segment="in-project" className="h-full bg-info" style={{ width: `${split.inProject}%` }} />
        {/* Waiting reads apart from in project without colour: a hatch in the card colour and a foreground divider. */}
        {split.waiting > 0 ? <span data-segment="waiting" className="h-full border-l border-foreground bg-warning bg-[repeating-linear-gradient(135deg,transparent_0_2px,var(--card)_2px_4px)]" style={{ width: `${split.waiting}%` }} /> : null}
      </div>
      <span className="text-xs text-muted-foreground">{label}</span>
    </div>
  )
  // Focusable, so the keyboard reaches every goal's line; the accessible name carries them all.
  return (
    <Tooltip>
      <TooltipTrigger render={<div role="group" tabIndex={0} aria-label={name} className="rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring" />}>{body}</TooltipTrigger>
      <TooltipContent side="bottom">
        <GoalsTip goals={goals} labels={labels} />
      </TooltipContent>
    </Tooltip>
  )
}

function waitText(m: Messages, wait: ProjectWait): string {
  switch (wait.kind) {
    case "suggestion_needs_calibration":
      return m.home_wait_calibration()
    case "apply_not_finished":
      return m.home_wait_apply()
    case "previous_view_holds":
      return m.home_wait_view()
  }
}

/** What the Project waits on, each wait once; an en dash when it waits on nothing. */
export function waitsText(m: Messages, waits: ProjectWait[]): string {
  const texts = [...new Set(waits.map((w) => waitText(m, w)))]
  return texts.length === 0 ? EMPTY : formatList(texts)
}

/** The Project's name over its subjects and rig count, muted. */
export function ProjectCell({ project }: { project: HomeProject }) {
  const m = useMessages()
  const { name, subjects, rigCount } = project.project
  const meta = m.home_project_meta({ subjects: subjects.length > 0 ? formatList(subjects) : EMPTY, rigs: m.project_rigs_count({ count: rigCount }) })
  return (
    <div className="flex min-w-0 flex-col">
      <span className="truncate font-medium">{name}</span>
      <span className="truncate text-xs text-muted-foreground">{meta}</span>
    </div>
  )
}
