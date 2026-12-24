/**
 * A session's Create Project (astro_plan-zzsrq; 065 PRJ-FR-01, PRJ-FR-08): the
 * New Project sheet opens from `/projects?new=open&target=&targetName=&rig=` with
 * that Target as the subject and that rig chosen, and creates nothing.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Equipment } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { routeSearch, stringifySearch } from "@/lib/route-contract"
import { ProjectsPage } from "./projects-page"

const savedRig = (id: string, name: string): Equipment => ({
  id,
  name,
  camera: null,
  telescope: null,
  focalLengthMm: null,
  pixelSizeUm: null,
  sensorWidthPx: null,
  sensorHeightPx: null,
  colorKind: null,
  decisionRevision: 1,
  state: "confirmed",
  provenance: { source: "user" },
})

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

function renderAt(path: string) {
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/projects", component: ProjectsPage, validateSearch: routeSearch("/projects") })
  const router = createRouter({ routeTree: root.addChildren([route]), stringifySearch, history: createMemoryHistory({ initialEntries: [path] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return router
}

describe("New Project from a session", () => {
  it("opens with the session's Target as the subject and its rig chosen, and creates nothing", async () => {
    const writes: string[] = []
    mockIPC((command, args) => {
      if (command === "plugin:event|listen") return (args as Record<string, unknown>).handler
      if (command === "library_list_equipment") return [savedRig("rig-esprit", "Esprit 100"), savedRig("rig-redcat", "RedCat 51")]
      if (command === "project_rows" || command === "project_list" || command === "goal_template_list") return []
      if (command === "project_create" || command === "project_add_sessions") writes.push(command)
      return null
    })
    const router = renderAt("/projects?new=open&target=t-ngc7000&targetName=NGC%207000&rig=rig-redcat")
    const dialog = await screen.findByRole("dialog", { name: m.newproject_title() })
    expect(await within(dialog).findByText("NGC 7000")).toBeInTheDocument()
    await waitFor(() => expect(within(dialog).getByRole("checkbox", { name: "RedCat 51" })).toBeChecked())
    expect(within(dialog).getByRole("checkbox", { name: "Esprit 100" })).not.toBeChecked()
    // The link is spent: the URL keeps no prefill.
    await waitFor(() => expect(router.state.location.search).toEqual({}))
    expect(writes).toEqual([])
  })

  it("refuses Create on a rig that is not saved, naming it on the Rigs field, until a saved rig is picked, and sends only that one", async () => {
    const created: Record<string, unknown>[] = []
    mockIPC((command, args) => {
      if (command === "plugin:event|listen") return (args as Record<string, unknown>).handler
      if (command === "library_list_equipment") return [savedRig("rig-esprit", "Esprit 100"), savedRig("rig-redcat", "RedCat 51")]
      if (command === "project_rows" || command === "project_list" || command === "goal_template_list") return []
      if (command === "project_create") {
        created.push(args as Record<string, unknown>)
        return { id: "p-new", name: "Cygnus", revision: 1 }
      }
      return null
    })
    renderAt("/projects?new=open&target=t-ngc7000&targetName=NGC%207000&rig=deleted-rig")
    const dialog = await screen.findByRole("dialog", { name: m.newproject_title() })
    const user = userEvent.setup()
    await user.type(await within(dialog).findByRole("textbox", { name: m.newproject_field_name() }), "Cygnus")
    await waitFor(() => expect(within(dialog).getByRole("checkbox", { name: "RedCat 51" })).not.toBeChecked())
    const create = within(dialog).getByRole("button", { name: m.newproject_create() })
    // FR-046: Create stays enabled; choosing it marks the Rigs field and creates nothing.
    expect(create).not.toHaveAttribute("aria-disabled", "true")
    await user.click(create)
    expect(created).toEqual([])
    expect(within(dialog).getByRole("group", { name: m.project_rigs() })).toHaveAccessibleDescription(expect.stringContaining(m.project_rig_required()))
    await user.click(within(dialog).getByRole("checkbox", { name: "RedCat 51" }))
    await user.click(within(dialog).getByRole("button", { name: m.newproject_create() }))
    await waitFor(() => expect(created).toHaveLength(1))
    expect(created[0]).toMatchObject({ rigIds: ["rig-redcat"] })
  })
})
