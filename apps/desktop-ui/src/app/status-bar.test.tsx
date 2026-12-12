import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { act, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { beforeEach, describe, expect, it } from "vitest"
import { recordNotification, resetNotificationHistory } from "@/components/app/notification-history"
import { NotificationBell, RunningWork } from "./status-bar"

async function renderBell() {
  const client = new QueryClient()
  const root = createRootRoute({
    component: () => (
      <QueryClientProvider client={client}>
        <NotificationBell />
      </QueryClientProvider>
    ),
  })
  render(<RouterProvider router={createRouter({ routeTree: root, history: createMemoryHistory({ initialEntries: ["/"] }) })} />)
  await screen.findByRole("button", { name: /^Notifications/ })
}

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
    const root = createRootRoute({ component: () => <RunningWork running={[]} archives={[]} nameOf={() => ""} wide={false} failed={false} onRetry={() => {}} archivesFailed={false} onRetryArchives={() => {}} /> })
    render(<RouterProvider router={createRouter({ routeTree: root, history: createMemoryHistory({ initialEntries: ["/"] }) })} />)
    expect((await screen.findByText("Idle")).hasAttribute("data-status-idle")).toBe(true)
  })
})
