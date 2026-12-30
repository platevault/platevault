/**
 * The Planning box's per-field criteria override (rpc8e) over a mocked
 * library host: the library default shows in a field that is not
 * overridden, each overridden field carries its own reset, and a save sends
 * the whole override at the revision read.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { PlanCriteriaValues, ProjectPlanCriteria, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { pickPlanningSite } from "@/components/domain/planning-site"
import { createShellRouter } from "@/routes"
import { overrideOf } from "./plan-criteria-override"
import { ProjectPage } from "./project-page"

const P = "11111111-1111-1111-1111-111111111111"
const curve = { distanceDeg: 40, widthDays: 7 }
const LIBRARY: PlanCriteriaValues = { minAltitudeDeg: 30, darkness: "astronomical", moon: { L: curve, R: curve, G: curve, B: curve, Ha: { distanceDeg: 20, widthDays: 5 }, SII: curve, OIII: curve }, minDurationMinutes: 60 }
const sourcesOf = (project: boolean) => {
  const s = (on: boolean) => (on ? "project" : "library") as "project" | "library"
  return { minAltitudeDeg: s(project), darkness: "library" as const, moon: { L: "library", R: "library", G: "library", B: "library", Ha: "library", SII: "library", OIII: "library" } as ProjectPlanCriteria["effective"]["sources"]["moon"], minDurationMinutes: "library" as const }
}
const read = (project: boolean): ProjectPlanCriteria => ({
  projectId: P,
  override: { minAltitudeDeg: project ? 45 : null, darkness: null, moon: {}, minDurationMinutes: null },
  revision: project ? 2 : 0,
  effective: { values: { ...LIBRARY, minAltitudeDeg: project ? 45 : 30 }, sources: sourcesOf(project), libraryRevision: 1, projectId: P, overrideRevision: project ? 2 : 0 },
})

const summary: ProjectSummary = { id: P, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: [], rigCount: 0, goalCount: 0 }

function host(project: boolean, opts: { lifecycle?: ProjectSummary["lifecycle"]; afterSave?: () => ProjectPlanCriteria | Promise<ProjectPlanCriteria> } = {}) {
  let saved = false
  const calls: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    switch (command) {
      case "project_list":
        return [{ ...summary, lifecycle: opts.lifecycle ?? "open" }]
      case "project_plan_criteria":
        return saved && opts.afterSave ? opts.afterSave() : read(project)
      case "project_save_plan_criteria":
        saved = true
        return read(true)
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "library_list_locations":
      case "archive_destinations":
      case "library_list_operations":
      case "prepare_profiles":
      case "project_previous_items":
        return []
      case "planning_list_sites":
        return { sites: [], defaultSiteId: null, settingsRevision: 1 }
      default:
        return null
    }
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
  act(() => pickPlanningSite(null))
})

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage })]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
}

const criteriaGroup = async () => (await screen.findByRole("heading", { name: "Criteria" })).closest("section")!

describe("overrideOf", () => {
  it("keeps only fields that depart from the library or are overridden already", () => {
    const base = read(true)
    const out = overrideOf(base, { ...base.effective.values, minDurationMinutes: 90, moon: { ...LIBRARY.moon, OIII: { distanceDeg: 55, widthDays: 7 } } })
    expect(out).toEqual({ minAltitudeDeg: 45, darkness: null, moon: { OIII: { distanceDeg: 55, widthDays: 7 } }, minDurationMinutes: 90 })
  })
})

describe("Planning box criteria override", { timeout: 30_000 }, () => {
  it("shows the library default in a field that is not overridden, with no reset", async () => {
    host(false)
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    expect(within(group).getByRole("spinbutton", { name: /Minimum altitude/ })).toHaveValue(30)
    expect(within(group).queryByRole("button", { name: /Use library default/ })).toBeNull()
  })

  it("shows the unit beside each number, not only in its label", async () => {
    host(false)
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    expect(within(within(group).getByRole("row", { name: /Minimum altitude/ })).getByText("°")).toBeInTheDocument()
    expect(within(within(group).getByRole("row", { name: /Shortest window/ })).getByText("min")).toBeInTheDocument()
    expect(within(within(group).getByRole("row", { name: /^L/ })).getByText("days")).toBeInTheDocument()
  })

  it("resets one overridden field to the library default and keeps the others", async () => {
    const user = userEvent.setup()
    const { sent } = host(true)
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    expect(within(group).getByRole("spinbutton", { name: /Minimum altitude/ })).toHaveValue(45)
    await user.click(within(within(group).getByRole("row", { name: /Minimum altitude/ })).getByRole("button", { name: "Use library default" }))
    await act(() => new Promise((resolve) => setTimeout(resolve, 30)))
    expect(sent("project_save_plan_criteria").at(-1)?.args).toEqual({ projectId: P, override: { minAltitudeDeg: null, darkness: null, moon: {}, minDurationMinutes: null }, expectedRevision: 2 })
  })

  it("saves an edited field as an override at the revision read", async () => {
    const user = userEvent.setup()
    const { sent } = host(false)
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    const field = within(group).getByRole("spinbutton", { name: /Shortest window/ })
    await user.clear(field)
    await user.type(field, "90")
    await user.click(within(group).getByRole("button", { name: "Save" }))
    await act(() => new Promise((resolve) => setTimeout(resolve, 30)))
    expect(sent("project_save_plan_criteria").at(-1)?.args).toEqual({ projectId: P, override: { minAltitudeDeg: null, darkness: null, moon: {}, minDurationMinutes: 90 }, expectedRevision: 0 })
  })

  it.each(["closed", "archived"] as const)("shows values without edit controls in a %s project", async (lifecycle) => {
    host(true, { lifecycle })
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    await within(group).findByText("45 °")
    expect(within(group).queryAllByRole("spinbutton")).toHaveLength(0)
    expect(within(group).queryByRole("button", { name: "Save" })).toBeNull()
    expect(within(group).queryByRole("button", { name: "Use library default" })).toBeNull()
  })

  it("keeps another unsaved edit editable after a reset and refetch", async () => {
    const user = userEvent.setup()
    const after = { ...read(false), revision: 3, effective: { ...read(false).effective, overrideRevision: 3, libraryRevision: 1 } }
    host(true, { afterSave: () => after })
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    const duration = within(group).getByRole("spinbutton", { name: /Shortest window/ })
    await user.clear(duration)
    await user.type(duration, "90")
    await user.click(within(within(group).getByRole("row", { name: /Minimum altitude/ })).getByRole("button", { name: "Use library default" }))
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
    expect(within(await criteriaGroup()).getByRole("spinbutton", { name: /Minimum altitude/ })).toHaveValue(30)
    expect(within(await criteriaGroup()).getByRole("spinbutton", { name: /Shortest window/ })).toHaveValue(90)
  })

  it("keeps an edit typed while the reset's new values load", async () => {
    const user = userEvent.setup()
    const after = { ...read(false), revision: 3, effective: { ...read(false).effective, overrideRevision: 3, libraryRevision: 1 } }
    let open: () => void = () => {}
    const held = new Promise<void>((resolve) => {
      open = resolve
    })
    host(true, { afterSave: () => held.then(() => after) })
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    await user.click(within(within(group).getByRole("row", { name: /Minimum altitude/ })).getByRole("button", { name: "Use library default" }))
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
    const duration = within(await criteriaGroup()).getByRole("spinbutton", { name: /Shortest window/ })
    await user.clear(duration)
    await user.type(duration, "90")
    open()
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
    expect(within(await criteriaGroup()).getByRole("spinbutton", { name: /Minimum altitude/ })).toHaveValue(30)
    expect(within(await criteriaGroup()).getByRole("spinbutton", { name: /Shortest window/ })).toHaveValue(90)
  })

  it.each([["Minimum altitude", "90"], ["Shortest window", "1441"]])("sends no write for %s = %s", async (name, value) => {
    const user = userEvent.setup()
    const { sent } = host(false)
    renderAt(`/projects/${P}`)
    const group = await criteriaGroup()
    const field = within(group).getByRole("spinbutton", { name: new RegExp(name) })
    await user.clear(field)
    await user.type(field, value)
    await user.click(within(group).getByRole("button", { name: "Save" }))
    await act(() => new Promise((resolve) => setTimeout(resolve, 30)))
    expect(sent("project_save_plan_criteria")).toHaveLength(0)
  })
})
