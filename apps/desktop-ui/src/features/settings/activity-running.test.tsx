/**
 * Activity's running view (`?running=1`, Home's "All N jobs"): every job Home
 * counts, of every kind, and nothing finished.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, within } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { ActivityPage } from "./activity-page"

const loose = (search: Record<string, unknown>) => search as Record<string, string>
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

it("lists every running job of every kind, not the finished history", async () => {
  const running = [
    { kind: "scan", operationId: "op-1" },
    { kind: "measurement", operationId: "op-2" },
    { kind: "project", projectName: "M31", operation: { id: "po-1", projectId: "p1" } },
    { kind: "storage", operationId: "so-1", action: "copy" },
  ]
  const finished = { id: "old", locationId: "l", state: "completed", startedAt: "2026-09-01T00:00:00Z", finishedAt: "2026-09-01T00:05:00Z" }
  mockIPC((command) => {
    if (command.startsWith("plugin:event|")) return command === "plugin:event|listen" ? 1 : null
    if (command === "home_dashboard") return { runningWork: running }
    if (command === "library_list_operations") return [finished]
    return []
  })
  const root = createRootRoute()
  const router = createRouter({
    routeTree: root.addChildren([createRoute({ getParentRoute: () => root, path: "/activity", component: ActivityPage, validateSearch: loose })]),
    history: createMemoryHistory({ initialEntries: ["/activity?running=1"] }),
  })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  await screen.findByText(m.home_job_project({ name: "M31" }))
  const rows = screen.getAllByRole("row").filter((r) => within(r).queryAllByRole("columnheader").length === 0)
  expect(rows).toHaveLength(4)
  expect(screen.getAllByText(m.import_copy()).length).toBeGreaterThan(0)
})
