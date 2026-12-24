/**
 * The parts every Add to Project dialog shares: which Projects it offers, how
 * a preview becomes the selection model's read, and what the additions add.
 */
import { describe, expect, it } from "vitest"
import type { ProjectAddition, ProjectSummary } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { additionItems, openProjects, previewRead } from "./add-to-project-dialog"

const project = (id: string, lifecycle: string) => ({ id, name: id, lifecycle }) as unknown as ProjectSummary
const addition = (over: object) => ({ targetId: "t1", projectRevision: 4, addsSubject: false, addedRig: null, ...over }) as unknown as ProjectAddition

describe("openProjects", () => {
  it("keeps only open Projects, and tolerates no read", () => {
    expect(openProjects([project("a", "open"), project("b", "closed")]).map((p) => p.id)).toEqual(["a"])
    expect(openProjects(undefined)).toEqual([])
  })
})

describe("previewRead", () => {
  it("is reading while fetching or without data, failed on error", () => {
    expect(previewRead({ isFetching: true, error: null, data: addition({}) }, "t1")).toBe("reading")
    expect(previewRead({ isFetching: false, error: new Error("x"), data: addition({}) }, "t1")).toBe("failed")
    expect(previewRead({ isFetching: false, error: null }, "t1")).toBe("reading")
  })
  it("is available only on the expected Target, at the Project revision", () => {
    expect(previewRead({ isFetching: false, error: null, data: addition({}) }, "t1")).toEqual({ available: true, revision: 4 })
    expect(previewRead({ isFetching: false, error: null, data: addition({}) }, "t2")).toEqual({ available: false, revision: 4 })
  })
})

describe("additionItems", () => {
  it("names the subject once and each rig once", () => {
    const rig = { id: "r1", name: "Rig" }
    const items = additionItems(m, [addition({ addsSubject: true, addedRig: rig }), addition({ addsSubject: true, addedRig: rig })])
    expect(items).toEqual([
      { label: m.home_adds(), value: m.home_adds_target_subject() },
      { label: m.home_adds(), value: m.session_adds_rig({ name: "Rig" }) },
    ])
  })
  it("is empty when nothing is added", () => {
    expect(additionItems(m, [addition({})])).toEqual([])
  })
})
