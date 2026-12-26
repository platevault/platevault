/** The Projects list row menu offers Edit… like the Project header does (J14 S6, 065 PRJ-FR-01). */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { ProjectPage } from "./project-page"
import { ProjectsPage } from "./projects-page"

const P = "11111111-1111-1111-1111-111111111111"
const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const record = { ...summary, notes: "pass" }

function host(failReads = 0) {
  let reads = 0
  mockIPC((command) => {
    switch (command) {
      case "plugin:event|listen":
        return 1
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "project_rows":
        return [{ ...summary, work: null }]
      case "project_list":
        return [summary]
      case "project_get":
        if (reads++ < failReads) throw new Error("read failed")
        return record
      case "library_list_locations":
      case "library_list_operations":
        return []
      default:
        return null
    }
  })
}

function renderProjects() {
  const history = createMemoryHistory({ initialEntries: ["/projects"] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/projects", component: ProjectsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage }),
  ]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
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

describe("Projects row menu", { timeout: 30_000 }, () => {
  it("offers Edit… and opens the name and notes dialog", async () => {
    const user = userEvent.setup()
    host()
    renderProjects()
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "Cygnus HOO" }) }))
    const menu = await screen.findByRole("menu")
    await user.click(within(menu).getByRole("menuitem", { name: `${m.project_edit()}…` }))
    await waitFor(() => expect(screen.getByDisplayValue("Cygnus HOO")).toBeTruthy())
    expect(screen.getByDisplayValue("pass")).toBeTruthy()
  })

  it("says the read failed after Edit…, and Retry opens the dialog", async () => {
    const user = userEvent.setup()
    host(1)
    renderProjects()
    await user.click(await screen.findByRole("button", { name: m.actions_for({ name: "Cygnus HOO" }) }))
    await user.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: `${m.project_edit()}…` }))
    expect(await screen.findByText(m.project_record_failed())).toBeTruthy()
    await user.click(screen.getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(screen.getByDisplayValue("Cygnus HOO")).toBeTruthy())
  })
})
