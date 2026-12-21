// @vitest-environment node
import { describe, expect, it } from "vitest"
import type { NextAction } from "@/api/ipc"
import { projectNextStep } from "./project-next-step"
import type { Messages } from "@/lib/i18n"

const m = new Proxy({}, { get: () => () => "x" }) as unknown as Messages
const link = (next: NextAction) => projectNextStep(m, "p-veil", next).link
const project = { to: "/projects/$projectId", params: { projectId: "p-veil" } }

describe("projectNextStep", () => {
  it("scopes Plan tonight to the Project", () =>
    expect(projectNextStep(m, "p-veil", { kind: "plan_tonight", targetIds: [] }).link).toEqual({ to: "/targets", search: { project: "p-veil" } }))

  // PRJ-AC-19: one row per rule of PRJ-FR-18.
  it("rule 1 opens Sessions filtered to Needs review, not the Project", () =>
    expect(link({ kind: "review_new_frames", sessions: 2 } as NextAction)).toEqual({ to: "/sessions", search: { filter: "needs-review" } }))

  it("rule 2 opens the Project at the step that waits", () => {
    expect(link({ kind: "waits_on_user", step: "view", waits: [] })).toEqual({ ...project, search: { stage: "view" } })
    expect(link({ kind: "waits_on_user", step: "sessions", waits: [] })).toEqual({ ...project, search: { stage: "sessions" } })
  })

  it("rule 3 opens Targets scoped to the Project", () => expect(link({ kind: "plan_tonight", targetIds: ["t"] })).toEqual({ to: "/targets", search: { project: "p-veil" } }))

  it.each([
    [{ kind: "apply_changes", changes: 3 } as const, "view"],
    [{ kind: "open_view" } as const, "view"],
    [{ kind: "add_sessions" } as const, "sessions"],
  ])("rule 4 %j opens the Project at %s", (next, stage) => expect(link(next)).toEqual({ ...project, search: { stage } }))
})
