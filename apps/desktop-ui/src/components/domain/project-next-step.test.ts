import { describe, expect, it } from "vitest"
import { projectNextStep } from "./project-next-step"
import type { Messages } from "@/lib/i18n"

const m = new Proxy({}, { get: () => () => "x" }) as unknown as Messages

describe("projectNextStep", () => {
  it("scopes Plan tonight to the Project", () =>
    expect(projectNextStep(m, "p-veil", { kind: "plan_tonight", targetIds: [] }).link).toEqual({ to: "/targets", search: { project: "p-veil" } }))
})
