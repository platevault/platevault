/**
 * Add selected Sessions to a New Project… through the real New Project sheet
 * (VSEL-AC-16, astro_plan-xv7s9 r3 probe 3): once Create and the add both
 * succeed, the handoff and the sheet close without asking to discard the
 * form; a refused add returns to the choice with the created Project.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { AddSessionsToProjectDialog, type NewProjectSheet } from "./features/library/add-to-project"
import { NewProjectDialog } from "./features/projects/new-project-dialog"

const S1 = "11111111-1111-1111-1111-111111111111"
const T1 = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
const RIG = { id: "rig-esprit", name: "Esprit 100", camera: null, telescope: null, focalLengthMm: null, pixelSizeUm: null, sensorWidthPx: null, sensorHeightPx: null, colorKind: null, decisionRevision: 1, state: "confirmed", provenance: { source: "user" } }
const CREATED = { id: "p-new", name: "Cygnus", lifecycle: "open", revision: 7, subjects: [], rigCount: 1, goalCount: 0 }
const CONFLICT = { code: "conflict", identity: S1, scope: null, retry: "review", currentRevision: 7, successors: [], window: null, correction: null, field: null, drift: null }

function host(refuseFirstAdd: boolean) {
  const calls: string[] = []
  let refuse = refuseFirstAdd
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "project_list") return calls.includes("project_create") ? [CREATED] : []
    if (command === "library_list_equipment") return [RIG]
    if (command === "goal_template_list") return []
    if (command === "project_create") {
      calls.push(command)
      return { id: CREATED.id, name: CREATED.name, revision: CREATED.revision }
    }
    if (command === "project_add_sessions") {
      calls.push(`${command}:${String(fields.projectId)}`)
      if (refuse) {
        refuse = false
        throw CONFLICT
      }
      return {}
    }
    return null
  })
  return calls
}

const Sheet: NewProjectSheet = (props) => <NewProjectDialog {...props} initialSubjects={[{ targetId: T1, name: "NGC 7000" }]} />

function view(onClose: () => void) {
  const root = createRootRoute()
  const index = createRoute({
    getParentRoute: () => root,
    path: "/",
    component: () => <AddSessionsToProjectDialog sessions={[{ sessionId: S1, targetId: T1, decisionRevision: 3 }]} newProject={Sheet} onClose={onClose} />,
  })
  const router = createRouter({ routeTree: root.addChildren([index]), history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

async function createProject(user: ReturnType<typeof userEvent.setup>) {
  const next = () => screen.getByRole("button", { name: m.newproject_title() })
  await waitFor(() => expect(next()).not.toHaveAttribute("aria-disabled", "true"))
  await user.click(next())
  await user.type(await screen.findByRole("textbox", { name: m.newproject_field_name() }), "Cygnus")
  await user.click(await screen.findByRole("checkbox", { name: "Esprit 100" }))
  const create = screen.getByRole("button", { name: m.newproject_create() })
  await waitFor(() => expect(create).not.toHaveAttribute("aria-disabled", "true"))
  await user.click(create)
}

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
})

describe("Add selected Sessions to a New Project… through the real sheet", () => {
  it("closes the handoff and the sheet once Create and the add succeed, with no discard prompt", async () => {
    const calls = host(false)
    const onClose = vi.fn()
    const user = userEvent.setup()
    view(onClose)
    await createProject(user)
    await waitFor(() => expect(calls).toEqual(["project_create", "project_add_sessions:p-new"]))
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1))
    expect(screen.queryByText(m.newproject_discard_title())).not.toBeInTheDocument()
  })

  it("a refused add returns to the choice with the created Project, and Add retries it without another Create", async () => {
    const calls = host(true)
    const onClose = vi.fn()
    const user = userEvent.setup()
    view(onClose)
    await createProject(user)
    await waitFor(() => expect(calls).toEqual(["project_create", "project_add_sessions:p-new"]))
    const add = () => screen.getByRole("button", { name: m.sessions_add_count({ count: 1 }) })
    await waitFor(() => expect(add()).not.toHaveAttribute("aria-disabled", "true"))
    expect(screen.queryByText(m.newproject_discard_title())).not.toBeInTheDocument()
    expect(onClose).not.toHaveBeenCalled()
    await user.click(add())
    await waitFor(() => expect(calls).toEqual(["project_create", "project_add_sessions:p-new", "project_add_sessions:p-new"]))
  })
})
