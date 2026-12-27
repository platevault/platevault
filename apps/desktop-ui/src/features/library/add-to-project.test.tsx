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
import { Toaster } from "@/test/toaster"
import { AddSessionsToProjectDialog, type NewProjectSheet, type SessionTarget } from "./add-to-project"

const S1 = "11111111-1111-1111-1111-111111111111"
const S2 = "22222222-2222-2222-2222-222222222222"
const T1 = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
const T2 = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
const BOTH = [
  { sessionId: S1, targetId: T1, decisionRevision: 3 },
  { sessionId: S2, targetId: T2, decisionRevision: 5 },
]

/** How many next `project_add_sessions` calls are refused as a conflict. */
let refuseAdds = 0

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
      if (refuseAdds > 0) {
        refuseAdds -= 1
        throw { code: "conflict", identity: S1, scope: null, retry: "review", currentRevision: 4, successors: [], window: null, correction: null, field: null, drift: null }
      }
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
  refuseAdds = 0
})

/** The Projects feature's sheet, as the route hands it in: Create reports the new Project's id, revision and name; Cancel closes it. */
const NewProjectStub: NewProjectSheet = ({ open, onOpenChange, onCreated }) => {
  const client = useQueryClient()
  return open ? (
    <div role="dialog" aria-label="New Project sheet">
      <button
        type="button"
        onClick={() =>
          void library.projectCreate("Cygnus", null, [], [], [], null).then((result) => {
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
const view = (onClose = () => undefined, sessions: SessionTarget[] = BOTH) => {
  client = createQueryClient()
  return render(
    <QueryClientProvider client={client}>
      <AddSessionsToProjectDialog sessions={sessions} newProject={NewProjectStub} onClose={onClose} />
      <Toaster />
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
  it("says in the dialog why Add is blocked when no selected session has a Target", async () => {
    host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    view(undefined, [{ sessionId: S2, targetId: null, decisionRevision: 5, name: "Night of 3 May" }])
    const reason = await screen.findByTestId("add-blocked-reason")
    expect(reason).toHaveTextContent(m.sessions_add_needs_target({ count: 1, names: "Night of 3 May" }))
    expect(reason).toHaveTextContent(m.actions_blocked({ action: m.newproject_title() }))
  })

  it("F-28: adds the sessions that have a Target and names the ones left out in the dialog and the result toast", async () => {
    const calls = host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const user = userEvent.setup()
    view(undefined, [BOTH[0]!, { sessionId: S2, targetId: null, decisionRevision: 5, name: "Night of 3 May" }])
    await waitFor(() => expect(screen.getByTestId("add-blocked-reason")).toHaveTextContent(m.sessions_add_left_out({ count: 1, names: "Night of 3 May" })))
    await user.click(await screen.findByRole("button", { name: m.sessions_add_count({ count: 1 }) }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]![1]).toMatchObject({ projectId: "p-1", sessions: [{ sessionId: S1, targetId: T1, decisionRevision: 3 }] })
    expect((calls[0]![1] as { sessions: unknown[] }).sessions).toHaveLength(1)
    // The partial-add toast, not the plain one, and it carries the left-out name.
    expect(await screen.findByText(m.sessions_added_some_to_project({ count: 1, project: "Cygnus HOO", skipped: 1, names: "Night of 3 May" }))).toBeInTheDocument()
    expect(screen.queryByText(m.sessions_added_to_project({ count: 1, project: "Cygnus HOO" }))).not.toBeInTheDocument()
  })

  it("F-28: the left-out names show the first three and a count of the rest", async () => {
    host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const none = (sessionId: string, name: string) => ({ sessionId, targetId: null, decisionRevision: 5, name })
    view(undefined, [BOTH[0]!, none("s-a", "A"), none("s-b", "B"), none("s-c", "C"), none("s-d", "D")])
    await waitFor(() => expect(screen.getByTestId("add-blocked-reason")).toHaveTextContent(m.sessions_add_left_out({ count: 4, names: "A, B, C +1" })))
  })

  it("adds every session with no partial-add wording when none is left out", async () => {
    const calls = host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const user = userEvent.setup()
    view()
    await user.click(await screen.findByRole("button", { name: m.sessions_add_count({ count: 2 }) }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(await screen.findByText(m.sessions_added_to_project({ count: 2, project: "Cygnus HOO" }))).toBeInTheDocument()
  })

  it("adds both sessions to an existing Project at its revision in one call", async () => {
    const calls = host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const user = userEvent.setup()
    view()
    await user.click(await screen.findByRole("button", { name: m.sessions_add_count({ count: 2 }) }))
    await waitFor(() => expect(calls).toHaveLength(1))
    expect(calls[0]![0]).toBe("project_add_sessions")
    expect(calls[0]![1]).toMatchObject({ projectId: "p-1", expectedRevision: 3, sessions: [{ sessionId: S1, targetId: T1, decisionRevision: 3 }, { sessionId: S2, targetId: T2, decisionRevision: 5 }] })
  })

  it("keeps Add unavailable while no selected session has a Target", async () => {
    const calls = host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const user = userEvent.setup()
    view(undefined, [{ sessionId: S2, targetId: null, decisionRevision: null }])
    const add = await screen.findByRole("button", { name: m.sessions_add_count({ count: 0 }) })
    await waitFor(() => expect(add).toHaveAttribute("aria-disabled", "true"))
    await user.click(add)
    expect(calls).toHaveLength(0)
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
    expect(calls[1]![1]).toMatchObject({ projectId: "p-new", expectedRevision: 7, sessions: [{ sessionId: S1, targetId: T1, decisionRevision: 3 }, { sessionId: S2, targetId: T2, decisionRevision: 5 }] })
  })

  it("r4 probe 2: New Project… sends no add when a chosen session loses its Target during the handoff, and returns to the choice with the created Project", async () => {
    const created = { id: "p-new", name: "Cygnus", lifecycle: "open", revision: 7, subjects: [], rigCount: 0, goalCount: 0 }
    const calls: ReturnType<typeof host> = host(() => (calls.some(([c]) => c === "project_create") ? [created] : []))
    const user = userEvent.setup()
    const { rerender } = view()
    await openNewProject(user)
    await screen.findByRole("dialog", { name: "New Project sheet" })
    const lost = [BOTH[0]!, { sessionId: S2, targetId: null, decisionRevision: 5 }]
    rerender(
      <QueryClientProvider client={client}>
        <AddSessionsToProjectDialog sessions={lost} newProject={NewProjectStub} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    await user.click(screen.getByRole("button", { name: "Create" }))
    const combobox = await screen.findByRole("combobox", { name: m.nav_projects() })
    await waitFor(() => expect(combobox).toHaveTextContent("Cygnus"))
    await new Promise((r) => setTimeout(r, 100))
    expect(calls.map(([c]) => c)).toEqual(["project_create"])
    // The session that lost its Target is left out; the other one waits for a fresh Add.
    expect(screen.getByRole("button", { name: m.sessions_add_count({ count: 1 }) })).not.toHaveAttribute("aria-disabled", "true")
  })

  it("break-it r5: New Project… sends no add when a selected session's read fails during the handoff", async () => {
    const calls = host(() => [])
    const user = userEvent.setup()
    const { rerender } = view()
    await openNewProject(user)
    await screen.findByRole("dialog", { name: "New Project sheet" })
    rerender(
      <QueryClientProvider client={client}>
        <AddSessionsToProjectDialog sessions={[BOTH[0]!, { ...BOTH[1]!, available: false }]} unread="read failed" newProject={NewProjectStub} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    await user.click(screen.getByRole("button", { name: "Create" }))
    await screen.findByRole("combobox", { name: m.nav_projects() })
    await new Promise((r) => setTimeout(r, 100))
    expect(calls.map(([c]) => c)).toEqual(["project_create"])
  })

  it("break-it r5: New Project… waits for a read in flight after Create, then adds once it settles unchanged", async () => {
    const calls = host(() => [])
    const user = userEvent.setup()
    const { rerender } = view()
    await openNewProject(user)
    await screen.findByRole("dialog", { name: "New Project sheet" })
    const shown = (sessions: SessionTarget[]) =>
      rerender(
        <QueryClientProvider client={client}>
          <AddSessionsToProjectDialog sessions={sessions} newProject={NewProjectStub} onClose={() => undefined} />
        </QueryClientProvider>,
      )
    shown([BOTH[0]!, { sessionId: S2, targetId: null, decisionRevision: 5, available: null }])
    await user.click(screen.getByRole("button", { name: "Create" }))
    await waitFor(() => expect(calls.map(([c]) => c)).toEqual(["project_create"]))
    await new Promise((r) => setTimeout(r, 100))
    expect(calls.map(([c]) => c)).toEqual(["project_create"])
    shown(BOTH)
    await waitFor(() => expect(calls.map(([c]) => c)).toEqual(["project_create", "project_add_sessions"]))
  })

  it("break-it r5: a refusal because a session went offline re-reads the library", async () => {
    let lists = 0
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "project_list") {
        lists += 1
        return [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }]
      }
      if (command === "project_add_sessions") throw { code: "source_unavailable", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
      return null
    })
    const user = userEvent.setup()
    view()
    await user.click(await screen.findByRole("button", { name: m.sessions_add_count({ count: 2 }) }))
    await waitFor(() => expect(lists).toBeGreaterThan(1))
  })

  it("r4 probe 1: keeps Add unavailable while a selected session is offline, and sends nothing", async () => {
    const calls = host(() => [{ id: "p-1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: [], rigCount: 1, goalCount: 0 }])
    const user = userEvent.setup()
    view(undefined, [BOTH[0]!, { ...BOTH[1]!, available: false }])
    const add = await screen.findByRole("button", { name: m.sessions_add_count({ count: 2 }) })
    await new Promise((r) => setTimeout(r, 100))
    expect(add).toHaveAttribute("aria-disabled", "true")
    await user.click(add)
    expect(calls).toHaveLength(0)
  })

  it("New Project… refused after the Project exists returns to the choice with it selected, and Add sends the refreshed revisions", async () => {
    refuseAdds = 1
    const created = { id: "p-new", name: "Cygnus", lifecycle: "open", revision: 8, subjects: [], rigCount: 0, goalCount: 0 }
    const calls: ReturnType<typeof host> = host(() => (calls.some(([c]) => c === "project_create") ? [created] : []))
    const user = userEvent.setup()
    const { rerender } = view()
    await openNewProject(user)
    await screen.findByRole("dialog", { name: "New Project sheet" })
    await user.click(screen.getByRole("button", { name: "Create" }))
    await waitFor(() => expect(calls.map(([c]) => c)).toEqual(["project_create", "project_add_sessions"]))
    // The list re-reads after the refusal: the rows now show the decisions made since.
    rerender(
      <QueryClientProvider client={client}>
        <AddSessionsToProjectDialog sessions={[{ ...BOTH[0]!, decisionRevision: 4 }, { ...BOTH[1]!, decisionRevision: 6 }]} newProject={NewProjectStub} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    const add = () => screen.getByRole("button", { name: m.sessions_add_count({ count: 2 }) })
    await waitFor(() => expect(add()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(add())
    await waitFor(() => expect(calls.map(([c]) => c)).toEqual(["project_create", "project_add_sessions", "project_add_sessions"]))
    expect(calls[2]![1]).toMatchObject({ projectId: "p-new", expectedRevision: 8, sessions: [{ sessionId: S1, decisionRevision: 4 }, { sessionId: S2, decisionRevision: 6 }] })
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
    await waitFor(() => expect(within(dialog).getByRole("button", { name: m.newproject_title() })).toHaveAccessibleDescription(expect.stringContaining("Couldn't read Projects")))
  })
})
