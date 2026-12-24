/**
 * Goals… with subject deadlines (PRJ-FR-23, PRJ-AC-33) over a mocked library
 * host: a Finish-by night saves per subject after the goals at the revision
 * they returned, a Target visible all year offers no season window, one with
 * a season starts from it, and a template apply shows the deadline it copied.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Project, SubjectDeadline } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { EFFECTIVE } from "@/test/plan-criteria"
import { GoalsDialog } from "./goals-dialog"

const P = "11111111-1111-1111-1111-111111111111"
const record: Project = {
  id: P,
  name: "Cygnus HOO",
  notes: null,
  lifecycle: "open",
  closedAt: null,
  revision: 4,
  createdAt: "2026-10-01T00:00:00Z",
  updatedAt: "2026-10-01T00:00:00Z",
  subjects: [{ id: "s1", targetId: "t-ngc7000", designation: "NGC 7000", name: null, deadline: null }],
  rigIds: ["rig"],
  goalTemplateId: null,
  balanceBandPercent: 10,
  planCriteria: EFFECTIVE,
  goals: [{ id: "g1", subjectId: "s1", kind: "integration", channel: "Ha", goalSeconds: 36_000 }],
}
const SEASON: SubjectDeadline = { kind: "season", from: "2026-07-01", to: "2026-10-15" }
const HOO = { id: "hoo", name: "HOO", builtin: true, revision: 1, goals: [{ kind: "integration", channel: "Ha", goalSeconds: 36_000 }], deadline: { kind: "finish_by", night: "2026-11-30" }, balanceBandPercent: 10 }

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    const answer = answers[command]
    if (answer) return answer(fields)
    return command === "goal_template_list" ? [HOO] : command === "target_season_window" ? null : null
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command) }
}

const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})
afterEach(() => {
  cleanup()
  clearMocks()
})

async function open(project: Project = record) {
  render(
    <QueryClientProvider client={createQueryClient()}>
      <GoalsDialog project={project} panels={[]} onClose={() => {}} />
    </QueryClientProvider>,
  )
  const dialog = await screen.findByRole("dialog", { name: m.project_goals_edit() })
  return { dialog, deadline: within(dialog).getByRole("region", { name: m.project_deadline_of({ subject: "NGC 7000" }) }), user: userEvent.setup() }
}

const save = (dialog: HTMLElement, user: ReturnType<typeof userEvent.setup>) => user.click(within(dialog).getByRole("button", { name: m.settings_save() }))

describe("Goals… deadlines", { timeout: 30_000 }, () => {
  it("saves a Finish-by night for the subject after the goals, at the revision they returned", async () => {
    const { sent } = host({ project_set_goals: () => ({ ...record, revision: 5 }), project_set_subject_deadline: () => ({ ...record, revision: 6 }) })
    const { dialog, deadline, user } = await open()
    await user.click(within(deadline).getByRole("button", { name: m.template_window_finish_by() }))
    fireEvent.change(within(deadline).getByLabelText(m.deadline_night()), { target: { value: "30/11/2026" } })
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_subject_deadline")).toHaveLength(1))
    expect(sent("project_set_goals")[0]!.args).toMatchObject({ expectedRevision: 4 })
    expect(sent("project_set_subject_deadline")[0]!.args).toEqual({ projectId: P, expectedRevision: 5, targetId: "t-ngc7000", deadline: { kind: "finish_by", night: "2026-11-30" } })
  })

  it("sends no deadline write when the deadline is unchanged", async () => {
    const { sent } = host({ project_set_goals: () => ({ ...record, revision: 5 }) })
    const { dialog, user } = await open()
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_goals")).toHaveLength(1))
    expect(sent("project_set_subject_deadline")).toEqual([])
  })

  it("blocks Save until a Finish-by night is picked", async () => {
    host()
    const { dialog, deadline, user } = await open()
    await user.click(within(deadline).getByRole("button", { name: m.template_window_finish_by() }))
    expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")
  })

  it("offers no season window for a Target visible all year", async () => {
    const { sent } = host({ target_season_window: () => null })
    const { deadline } = await open()
    await waitFor(() => expect(sent("target_season_window")).toHaveLength(1))
    expect(sent("target_season_window")[0]!.args).toEqual({ targetId: "t-ngc7000" })
    expect(within(deadline).getAllByRole("button")).toHaveLength(2)
    expect(within(deadline).queryByRole("button", { name: m.deadline_mode_season() })).toBeNull()
  })

  it("starts a season from the Target's window and saves it", async () => {
    const { sent } = host({ target_season_window: () => SEASON, project_set_goals: () => ({ ...record, revision: 5 }), project_set_subject_deadline: () => ({ ...record, revision: 6 }) })
    const { dialog, deadline, user } = await open()
    await user.click(await within(deadline).findByRole("button", { name: m.deadline_mode_season() }))
    expect(within(deadline).getByLabelText(m.deadline_season_from())).toHaveValue("01/07/2026")
    await save(dialog, user)
    await waitFor(() => expect(sent("project_set_subject_deadline")).toHaveLength(1))
    expect(sent("project_set_subject_deadline")[0]!.args).toMatchObject({ deadline: SEASON })
  })

  it("shows the deadline a template copies onto the subject", async () => {
    host({ project_apply_goal_template: () => ({ ...record, revision: 5, subjects: [{ ...record.subjects[0]!, deadline: { kind: "finish_by", night: "2026-11-30" } }] }) })
    const { dialog, deadline, user } = await open({ ...record, goals: [] })
    await user.click(within(within(dialog).getByRole("region", { name: "NGC 7000" })).getByRole("button", { name: m.goal_add() }))
    await user.click(await screen.findByRole("menuitem", { name: m.goal_from_template() }))
    fireEvent.click(await screen.findByRole("menuitem", { name: "HOO" }))
    await waitFor(() => expect(within(deadline).getByLabelText(m.deadline_night())).toHaveValue("30/11/2026"))
  })
})
