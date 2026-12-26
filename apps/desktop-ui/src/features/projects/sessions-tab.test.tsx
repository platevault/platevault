/**
 * The goal progress lines: in project beside captured and goal, the time
 * below bar, a mosaic subject's weakest panel and the channel ratio
 * (PRJ-FR-03, PRJ-AC-03, PRJ-AC-07, PRJ-AC-13).
 */
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { GoalProgress, ProjectSessionMember, ProjectSuggestion, SubjectDeadlineProgress, SubjectProgress } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { admissionText, progressLines, siteText } from "./sessions-tab"

afterEach(cleanup)

const SUBJECT = "sub-1"
const tally = (seconds: number) => ({ frames: 0, seconds, unknownExposureFrames: 0, unknownImageTypeFrames: 0 })
const H = 3600

function goal(channel: string, goalSeconds: number, inProject: number, captured: number, over: Partial<GoalProgress> = {}): GoalProgress {
  return {
    goal: { id: `g-${channel}`, subjectId: SUBJECT, groupId: null, kind: "integration", channel, goalSeconds },
    inProject: tally(inProject),
    captured: tally(captured),
    met: inProject >= goalSeconds,
    qualityBars: [],
    unknownForBar: 0,
    belowBar: tally(0),
    ...over,
  } as GoalProgress
}

const ctx = { m, groupName: (id: string) => (id === "p2" ? "Panel 2" : "Panel 1") }
const show = (goals: GoalProgress[], subjects: SubjectProgress[] = []) => render(<>{progressLines(ctx, goals, subjects, () => "NGC 7000")}</>)

describe("goal progress lines", () => {
  it("words in project, captured and goal exactly, and reads unmet", () => {
    show([goal("Ha", 10 * H, 6 * H + 600, 9 * H + 900)])
    expect(screen.getByText("Ha 6h10 in project · 9h15 captured · goal 10h")).toBeInTheDocument()
    expect(screen.getByText(m.project_goal_unmet())).toBeInTheDocument()
  })

  it("never shows in project above captured", () => {
    show([goal("Ha", 10 * H, 9 * H, 8 * H)])
    expect(screen.getByText("Ha 8h in project · 8h captured · goal 10h")).toBeInTheDocument()
  })

  it("shows the time below bar", () => {
    show([goal("Ha", 10 * H, 6 * H, 9 * H, { belowBar: tally(5400) })])
    expect(screen.getByText("+1.5 h below bar")).toBeInTheDocument()
  })

  it("shows no below-bar text when none is below bar or the snapshot predates the field", () => {
    show([goal("Ha", 10 * H, 6 * H, 9 * H, { belowBar: undefined })])
    expect(screen.queryByText(/below bar/)).toBeNull()
  })

  it("shows a mosaic subject's weakest panel and incomplete", () => {
    show([goal("Ha", 5 * H, 3 * H, 3 * H)], [{ subjectId: SUBJECT, complete: false, weakestGroup: "p2", channels: [] }])
    expect(screen.getByText(/NGC 7000: incomplete/)).toHaveTextContent("Weakest panel: Panel 2")
  })

  it("shows the counted and goal channel ratios", () => {
    show(
      [goal("Ha", 10 * H, 8 * H, 8 * H), goal("OIII", 10 * H, 2 * H, 2 * H)],
      [{ subjectId: SUBJECT, complete: false, weakestGroup: null, channels: [{ channel: "Ha", goalSeconds: 10 * H, countedSeconds: 8 * H }, { channel: "OIII", goalSeconds: 10 * H, countedSeconds: 2 * H }] }],
    )
    const line = screen.getByText(/NGC 7000: incomplete/)
    expect(line).toHaveTextContent("Ha: 80 % of counted time · 50 % of goal time")
    expect(line).toHaveTextContent("OIII: 20 % of counted time · 50 % of goal time")
  })

  it("says how many nights are left on a subject's deadline", () => {
    const subjects: SubjectProgress[] = [{ subjectId: SUBJECT, complete: false, weakestGroup: null, channels: [] }]
    const deadlines: SubjectDeadlineProgress[] = [{ subjectId: SUBJECT, deadline: { kind: "finish_by", night: "2026-11-30" }, state: "open", nightsLeft: 12, opensIn: 0 }]
    render(<>{progressLines(ctx, [goal("Ha", 5 * H, 3 * H, 3 * H)], subjects, () => "NGC 7000", deadlines)}</>)
    expect(screen.getByText(/NGC 7000: incomplete/)).toHaveTextContent(m.domain_window_nights_left({ count: 12, n: "12" }))
  })
})

describe("held session capture site (PRJ-AC-04, PRJ-FR-06)", () => {
  const read = (site: ProjectSessionMember["site"]) => siteText(m, site)

  it("shows each session's own saved site by name", () => {
    expect(read({ state: "site", siteId: "a", name: "Backyard" })).toBe("Backyard")
    expect(read({ state: "site", siteId: "b", name: "Dark Sky Farm" })).toBe("Dark Sky Farm")
  })

  it("reads an unknown site as Unknown and never defaults it", () => {
    expect(read({ state: "unknown" })).toBe("Unknown")
    expect(read({ state: "conflicting" })).toBe(m.project_site_conflicting())
    expect(read({ state: "unmatched" })).toBe(m.project_site_unmatched())
  })
})

describe("suggestion admission text (PRJ-FR-09, PRJ-AC-39)", () => {
  const suggestion = (blockers: ProjectSuggestion["blockers"]) => ({ sessionId: "s", subjectId: "u", targetId: "t", rigId: "r", basis: { groupingRevision: 1, calibrationGeneration: 1 }, blockers }) as ProjectSuggestion
  const unsettled = (kind: "flat" | "dark" | "bias") => suggestion([{ blocker: "calibration_unsettled", kinds: [kind] }] as ProjectSuggestion["blockers"])

  it.each([
    ["flat", "Choose its flats first"],
    ["dark", "Choose its darks first"],
    ["bias", "Choose its bias first"],
  ] as const)("reads %s as its own choose-first line", (kind, text) => {
    expect(admissionText(m, unsettled(kind))).toBe(text)
  })

  it("names every unsettled kind in one line, not one per round trip (F-40)", () => {
    const all = suggestion([{ blocker: "calibration_unsettled", kinds: ["bias", "dark", "flat"] }] as ProjectSuggestion["blockers"])
    expect(admissionText(m, all)).toBe("Choose its bias, darks and flats first")
  })

  it("reads Ready once nothing blocks the session", () => {
    expect(admissionText(m, suggestion([]))).toBe(m.status_ready())
  })
})
