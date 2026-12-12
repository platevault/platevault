import type { GoalProgress, HomeProject, NextAction } from "@/api/ipc"

const tally = (frames: number, seconds: number | null) => ({ frames, seconds, unknownExposureFrames: 0, unknownImageTypeFrames: 0 })

const timeGoal = (id: string, channel: string, goalHours: number, inHours: number, capturedHours: number): GoalProgress => ({
  goal: { id, subjectId: "s-1", kind: "integration", channel, goalSeconds: goalHours * 3600 },
  inProject: tally(Math.round(inHours * 12), inHours * 3600),
  captured: tally(Math.round(capturedHours * 12), capturedHours * 3600),
  met: inHours >= goalHours,
  qualityBars: [],
  unknownForBar: 0,
})

const frameGoal = (id: string, goalFrames: number, inFrames: number, capturedFrames: number): GoalProgress => ({
  goal: { id, subjectId: "s-1", kind: "frame_count", channel: null, goalFrames },
  inProject: tally(inFrames, null),
  captured: tally(capturedFrames, null),
  met: inFrames >= goalFrames,
  qualityBars: [],
  unknownForBar: 0,
})

const project = (id: string, name: string, goals: GoalProgress[], next: NextAction): HomeProject => ({
  project: { id, name, lifecycle: "open", revision: 1, subjects: ["NGC 7000"], rigCount: 1, goalCount: goals.length },
  goals,
  pendingChanges: 0,
  next,
  nightsLeft: null,
  deadline: null,
})

/** One Project per stage, then the goal variants: frames, several goals, none. */
export const OPEN_WORK_SAMPLES: { project: HomeProject }[] = [
  { project: project("ow-goals", "No goals yet", [], { kind: "add_sessions" }) },
  { project: project("ow-review", "Reviewing", [timeGoal("g1", "Ha", 10, 6.4, 7.6)], { kind: "open_view" }) },
  { project: project("ow-frames", "Frame goal", [frameGoal("g2", 120, 80, 95)], { kind: "add_sessions" }) },
  { project: project("ow-several", "Several goals", [timeGoal("g3", "Ha", 10, 10, 10), timeGoal("g4", "OIII", 8, 2, 3)], { kind: "apply_changes", changes: 4 }) },
]
