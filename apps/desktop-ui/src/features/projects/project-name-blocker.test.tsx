/**
 * 063 FR-046 in Edit… and Duplicate…: an empty name is shown on the Name field, Save and Duplicate stay enabled,
 * and choosing the action focuses the field and writes nothing.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Project } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { EFFECTIVE } from "@/test/plan-criteria"
import { ProjectDetailsDialog } from "./details-dialog"
import { DuplicateProjectDialog } from "./duplicate-dialog"
import type { ProjectHeader } from "./queries"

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
  subjects: [],
  rigIds: [],
  goalTemplateId: null,
  balanceBandPercent: 10,
  planCriteria: EFFECTIVE,
  goals: [],
}
// Both dialogs read only the id and the name of the header.
const header = { id: P, name: record.name } as ProjectHeader

/** The library's refusal of a name another Project holds: invalid_input on the `name` field. */
const NAME_TAKEN = { code: "invalid_input", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: "name" }

function host({ refuseName = false }: { refuseName?: boolean } = {}) {
  const written: string[] = []
  mockIPC((command, args) => {
    if (command === "plugin:event|listen") return (args as Record<string, unknown>).handler
    if (command === "project_get") return record
    if (command === "project_inputs") return { desired: { sessions: [], captures: [] }, heldFrames: [], suggestions: [] }
    if (command === "project_update" || command === "project_duplicate") {
      written.push(command)
      if (refuseName) throw NAME_TAKEN
    }
    return null
  })
  return written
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

function renderAt(node: React.ReactNode) {
  const root = createRootRoute()
  const router = createRouter({ routeTree: root.addChildren([createRoute({ getParentRoute: () => root, path: "/", component: () => node })]), history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return userEvent.setup()
}

describe("Project name blocker", { timeout: 30_000 }, () => {
  it("Edit…: Save stays enabled, an empty name is marked on its field, focused, and nothing is written", async () => {
    const written = host()
    const user = renderAt(<ProjectDetailsDialog header={header} open onOpenChange={() => {}} />)
    const name = await screen.findByRole("textbox", { name: new RegExp(m.newproject_field_name()) })
    await user.clear(name)
    const save = screen.getByRole("button", { name: m.settings_save() })
    expect(save).not.toHaveAttribute("aria-disabled", "true")
    await user.click(save)
    expect(name).toHaveAttribute("aria-invalid", "true")
    expect(name).toHaveAccessibleDescription(m.project_name_required())
    expect(name).toHaveFocus()
    expect(written).toEqual([])
  })

  it("Duplicate…: Duplicate stays enabled, an empty name is marked on its field, focused, and nothing is written", async () => {
    const written = host()
    const user = renderAt(<DuplicateProjectDialog header={header} open onOpenChange={() => {}} />)
    const name = await screen.findByRole("textbox", { name: new RegExp(m.newproject_field_name()) })
    await user.clear(name)
    const duplicate = await screen.findByRole("button", { name: m.project_duplicate() })
    await user.click(duplicate)
    expect(name).toHaveAttribute("aria-invalid", "true")
    expect(name).toHaveAccessibleDescription(m.project_name_required())
    expect(name).toHaveFocus()
    expect(written).toEqual([])
  })

  it("Edit…: a name another Project holds is said on the field, and typing clears it", async () => {
    const written = host({ refuseName: true })
    const user = renderAt(<ProjectDetailsDialog header={header} open onOpenChange={() => {}} />)
    const name = await screen.findByRole("textbox", { name: new RegExp(m.newproject_field_name()) })
    await user.clear(name)
    await user.type(name, "Veil")
    await user.click(screen.getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(name).toHaveAccessibleDescription(m.project_error_name_taken({ name: "Veil" })))
    expect(name).toHaveAttribute("aria-invalid", "true")
    expect(written).toEqual(["project_update"])
    await user.type(name, "s")
    await waitFor(() => expect(name).not.toHaveAccessibleDescription(m.project_error_name_taken({ name: "Veil" })))
  })

  it("Duplicate…: the default “(copy)” name of a second Duplicate is refused on the field", async () => {
    const written = host({ refuseName: true })
    const user = renderAt(<DuplicateProjectDialog header={header} open onOpenChange={() => {}} />)
    const name = await screen.findByRole("textbox", { name: new RegExp(m.newproject_field_name()) })
    const copy = m.project_duplicate_name({ name: record.name })
    expect(name).toHaveValue(copy)
    const duplicate = () => screen.getByRole("button", { name: m.project_duplicate() })
    await waitFor(() => expect(duplicate()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(duplicate())
    await waitFor(() => expect(name).toHaveAccessibleDescription(m.project_error_name_taken({ name: copy })))
    expect(name).toHaveAttribute("aria-invalid", "true")
    expect(written).toEqual(["project_duplicate"])
  })
})
