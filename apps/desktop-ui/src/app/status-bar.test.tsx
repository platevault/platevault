import { createMemoryHistory, createRoute, createRootRoute, Outlet, createRouter, RouterProvider } from "@tanstack/react-router"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { act, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { beforeEach, describe, expect, it, vi } from "vitest"
import { toast } from "@/components/app/feedback"
import { scan } from "@/features/settings/__fixtures__/settings-host"
import { recordNotification, resetNotificationHistory } from "@/components/app/notification-history"
import type { ActivityOperation, RunningWork as RunningJob } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { issuesWords, NotificationBell, otherJobs, RunningWork, shownCounts } from "./status-bar"

async function renderBell() {
  const client = new QueryClient()
  const root = createRootRoute({
    component: () => (
      <QueryClientProvider client={client}>
        <NotificationBell />
        <Outlet />
      </QueryClientProvider>
    ),
  })
  const session = createRoute({ getParentRoute: () => root, path: "/sessions/s1", component: () => <h1>Session s1</h1> })
  const router = createRouter({ routeTree: root.addChildren([session]), history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(<RouterProvider router={router} />)
  await screen.findByRole("button", { name: /^Notifications/ })
}

vi.mock("@/api/ipc", async (original) => {
  const actual = await original<typeof import("@/api/ipc")>()
  return { ...actual, library: { ...actual.library, libraryCancelScan: vi.fn().mockResolvedValue({ ok: true, data: {} }) } }
})

describe("NotificationBell (063 FR-038)", () => {
  beforeEach(() => resetNotificationHistory())

  it("reads 'Notifications' with no count when nothing is unread", async () => {
    await renderBell()
    expect(screen.getByRole("button", { name: "Notifications" })).toBeTruthy()
  })

  it("shows the unread count, and opening the history lists the words and clears the count", async () => {
    const user = userEvent.setup()
    await renderBell()
    act(() => {
      recordNotification("Import finished")
      recordNotification("Scan finished")
    })
    const bell = screen.getByRole("button", { name: "Notifications: 2 unread" })
    expect(bell.textContent).toBe("2")
    await user.click(bell)
    const panel = await screen.findByRole("dialog", { name: "Notifications" })
    expect(within(panel).getAllByRole("listitem").map((row) => row.textContent?.replace(/\d\d:\d\d$/, ""))).toEqual(["Scan finished", "Import finished"])
    expect(screen.getByRole("button", { name: "Notifications" }).textContent).toBe("")
  })

  it("says so when the history is empty", async () => {
    const user = userEvent.setup()
    await renderBell()
    await user.click(screen.getByRole("button", { name: "Notifications" }))
    expect(await screen.findByText("No notifications")).toBeTruthy()
  })
})

describe("RunningWork idle (063 FR-038)", () => {
  it("reads Idle when nothing runs", async () => {
    const root = createRootRoute({ component: () => <RunningWork running={[]} archives={[]} jobs={[]} nameOf={() => ""} wide={false} failed={false} onRetry={() => {}} archivesFailed={false} onRetryArchives={() => {}} /> })
    render(<RouterProvider router={createRouter({ routeTree: root, history: createMemoryHistory({ initialEntries: ["/"] }) })} />)
    expect((await screen.findByText("Idle")).hasAttribute("data-status-idle")).toBe(true)
  })
})

const storageJob = (operationId: string): RunningJob => ({ kind: "storage", operationId, action: "copy", items: 1, updatedAt: "2026-12-22T10:00:00Z" })

describe("Running jobs in the bar (F-34)", () => {
  it("names a running job instead of reading Idle", async () => {
    const root = createRootRoute({ component: () => <RunningWork running={[]} archives={[]} jobs={[storageJob("job1")]} nameOf={() => ""} wide={false} failed={false} onRetry={() => {}} archivesFailed={false} onRetryArchives={() => {}} /> })
    render(<RouterProvider router={createRouter({ routeTree: root, history: createMemoryHistory({ initialEntries: ["/"] }) })} />)
    expect(await screen.findByRole("link", { name: m.import_copy() })).toBeTruthy()
    expect(screen.queryByText(m.status_bar_idle())).toBeNull()
  })

  it("leaves out scans and jobs an archive row already shows", () => {
    const archive = { id: "job1" } as ActivityOperation
    const scanJob = { kind: "scan", operationId: "s1" } as RunningJob
    expect(otherJobs([scanJob, storageJob("job1"), storageJob("job2")], [archive]).map((w) => (w.kind === "storage" ? w.operationId : ""))).toEqual(["job2"])
  })
})

describe("Counter words match the counters (F-35)", () => {
  it("counts the processes to stack as info in both", () => {
    const counts = shownCounts({ danger: 0, warning: 28, info: 8 }, 12)
    expect(counts.info).toBe(20)
    expect(issuesWords(m, counts)).toContain(m.status_bar_info({ count: 20 }))
  })
})

describe("Notification history (J38 S12)", () => {
  beforeEach(() => resetNotificationHistory())

  it("links the import entry to the surface that owns it", async () => {
    const user = userEvent.setup()
    await renderBell()
    act(() => {
      toast({ message: "Import finished · 12 frames", href: "/sessions/s1" })
      toast({ message: "Scan finished" })
    })
    await user.click(screen.getByRole("button", { name: "Notifications: 2 unread" }))
    const panel = await screen.findByRole("dialog", { name: "Notifications" })
    expect(within(panel).queryByRole("link", { name: "Scan finished" })).toBeNull()
    await user.click(within(panel).getByRole("link", { name: "Import finished · 12 frames" }))
    expect((await screen.findByRole("heading", { name: "Session s1" })).textContent).toBe("Session s1")
  })

  it("keeps the latest 12 entries, newest first", async () => {
    const user = userEvent.setup()
    await renderBell()
    act(() => {
      for (let n = 1; n <= 13; n++) recordNotification(`Note ${n}`)
    })
    await user.click(screen.getByRole("button", { name: /^Notifications/ }))
    const panel = await screen.findByRole("dialog", { name: "Notifications" })
    const rows = within(panel).getAllByRole("listitem").map((row) => row.textContent?.replace(/\d\d:\d\d$/, ""))
    expect(rows).toHaveLength(12)
    expect(rows[0]).toBe("Note 13")
    expect(rows[11]).toBe("Note 2")
  })
})

describe("Cancel the last scan (J38 S10)", () => {
  it("moves keyboard focus to the bell, not an issue counter", async () => {
    const user = userEvent.setup()
    const root = createRootRoute({
      component: () => (
        <footer>
          <RunningWork running={[scan("s1", "loc1", "running")]} archives={[]} jobs={[]} nameOf={() => "Astro-T7 captures"} wide failed={false} onRetry={() => {}} archivesFailed={false} onRetryArchives={() => {}} />
          <button type="button" data-status-counter="danger">
            Errors: 2
          </button>
          <button type="button" data-status-bell="0">
            Notifications
          </button>
        </footer>
      ),
    })
    render(<RouterProvider router={createRouter({ routeTree: root, history: createMemoryHistory({ initialEntries: ["/"] }) })} />)
    await user.click(await screen.findByRole("button", { name: "Cancel: Scanning Astro-T7 captures" }))
    expect(document.activeElement?.textContent).toBe("Notifications")
  })
})
