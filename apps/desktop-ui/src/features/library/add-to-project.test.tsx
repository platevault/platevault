/**
 * Add to Project for several selected sessions (VSEL-AC-16, J14 S7): one
 * `project_add_sessions` call with every session, and for New Project…
 * only after `project_create` has returned; cancelling sends none.
 */
import { QueryClientProvider, useQueryClient } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { library } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { AddSessionsToProjectDialog, type NewProjectSheet } from "./add-to-project"

const S1 = "11111111-1111-1111-1111-111111111111"
const S2 = "22222222-2222-2222-2222-222222222222"

function host(projects: () => unknown[]) {
  const calls: [string, Record<string, unknown>][] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "project_list") return projects()
    if (command === "project_create") {
      calls.push([command, fields])
      return { id: "p-new", name: "Cygnus", revision: 7 }
    }
    if (command === "project_add_sessions") {
      calls.push([command, fields])
      return {}
    }
    return null
  })
  return calls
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

/** The Projects feature's sheet, as the route hands it in: Create reports the new Project's id, revision and name; Cancel closes it. */
const NewProjectStub: NewProjectSheet = ({ open, onOpenChange, onCreated }) => {
  const client = useQueryClient()
  return open ? (
    <div role="dialog" aria-label="New Project sheet">
      <button
        type="button"
        onClick={() =>
          void library.projectCreate("Cygnus", null, [], [], []).then((result) => {
            if (!result.ok) return
            onCreated(result.data.id, result.data.revision, result.data.name)
            void client.invalidateQueries()
            onOpenChange(false)
          })
        }
      >
        Create
      </button>
      <button type="button" onClick={() => onOpenChange(false)}>
        Cancel
      </button>
    </div>
  ) : null
}

let client = createQueryClient()
const view = (onClose = () => undefined) => {
  client = createQueryClient()
  return render(
    <QueryClientProvider client={client}>
      <AddSessionsToProjectDialog sessionIds={[S1, S2]} newProject={NewProjectStub} onClose={onClose} />
    </QueryClientProvider>,
  )
}

async function openNewProject(user: ReturnType<typeof userEvent.setup>) {
  // The confirm button is replaced once the Project list has loaded, so it is read again.
  const button = () => screen.getByRole("button", { name: m.newproject_title() })
  await waitFor(() => expect(button()).not.toHaveAttribute("aria-disabled", "true"))
  await user.click(button())
}

describe("Add selected Sessions to a Project", () => {
  it("adds both sessions to an existing Project at its revision in one call", async () => {
    const calls = host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const user = userEvent.setup()
    view()
    await user.click(await screen.findByRole("button", { name: m.sessions_add_count({ count: 2 }) }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]![0]).toBe("project_add_sessions")
    expect(calls[0]![1]).toMatchObject({ projectId: "p-1", expectedRevision: 3, sessions: [{ sessionId: S1 }, { sessionId: S2 }] })
  })

  it("New Project… adds the sessions only after the Project is created, at its revision", async () => {
    const calls = host(() => [])
    const user = userEvent.setup()
    view()
    await openNewProject(user)
    expect(calls).toHaveLength(0)
    await screen.findByRole("dialog", { name: "New Project sheet" })
    expect(calls).toHaveLength(0)
    await user.click(screen.getByRole("button", { name: "Create" }))
    await waitFor(() => expect(calls.map(([c]) => c)).toEqual(["project_create", "project_add_sessions"]))
    expect(calls[1]![1]).toMatchObject({ projectId: "p-new", expectedRevision: 7, sessions: [{ sessionId: S1 }, { sessionId: S2 }] })
  })

  it("cancelling New Project… sends no add", async () => {
    const calls = host(() => [])
    const user = userEvent.setup()
    view()
    await openNewProject(user)
    await screen.findByRole("dialog", { name: "New Project sheet" })
    await user.click(screen.getByRole("button", { name: "Cancel" }))
    expect(calls).toHaveLength(0)
  })

  it("keeps the dialog open with an error when the chosen Project is gone, and adds nothing", async () => {
    const open = (id: string, name: string) => ({ id, name, lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 })
    let list = [open("p-1", "Alpha"), open("p-2", "Beta")]
    const calls = host(() => list)
    const user = userEvent.setup()
    const onClose = vi.fn()
    view(onClose)
    await screen.findByRole("button", { name: m.sessions_add_count({ count: 2 }) })
    const trigger = screen.getByRole("combobox", { name: m.nav_projects() })
    trigger.focus()
    await user.keyboard("{ArrowDown}")
    await user.click(await screen.findByRole("option", { name: "Beta" }))
    list = [open("p-1", "Alpha")]
    await client.invalidateQueries()
    await waitFor(() => expect(client.isFetching()).toBe(0))
    await user.click(screen.getByRole("button", { name: m.sessions_add_count({ count: 2 }) }))
    expect(await screen.findByText(m.action_failure_not_found())).toBeInTheDocument()
    expect(calls).toHaveLength(0)
    expect(onClose).not.toHaveBeenCalled()
  })

  it("shows a failed Project list read as an error, not as an empty list", async () => {
    mockIPC((command, args) => {
      if (command === "plugin:event|listen") return (args as Record<string, unknown>).handler
      if (command === "project_list") throw { code: "persistence_failure", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
      return null
    })
    view()
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(within(dialog).getByRole("button", { name: m.newproject_title() })).toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).getByRole("button", { name: m.newproject_title() })).toHaveAccessibleDescription(expect.stringContaining(m.action_failure_persistence_failure()))
  })
})
