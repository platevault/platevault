/**
 * Sessions row keys (063 FR-042a-AC-03, per-page spec `row-keys.md`, page 1 of 4): X dismisses and U restores the issues the
 * focused row owns, or those of every selected row; one Ctrl+Z puts the whole batch back.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { SessionSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { useHotkeyDispatcher } from "@/app/hotkeys-runtime"
import { setLocale } from "@/app/preferences"
import { routeSearch, stringifySearch } from "@/lib/route-contract"
import { withBrowse } from "@/test/browse-host"
import { SessionsPage } from "./sessions-page"

const KEY = (n: number) => `capture-v1|type=light|night=2026-09-1${n}@date-loc-noon|filter=Ha|exposure_s=300`
const summary = (n: number): SessionSummary =>
  ({
    session: { id: `s${n}`, key: KEY(n), groupingRevision: 1, decisionRevision: 1, assetIds: [], provisional: [], dateBasis: "date-loc-noon", name: null, notes: null },
    locationIds: [],
    assetCount: 1,
    captureCount: 1,
    availability: "available",
    lastObservedAt: null,
    provisional: false,
    successors: [],
    rig: null,
  }) as SessionSummary

/** A dismissable issue the session owns. */
const issue = (n: number, over: Record<string, unknown> = {}) => ({ id: `i${n}`, kind: "pin-drift", severity: "warning", count: 1, bytes: null, name: `s${n}`, owner: { kind: "session", id: `s${n}` }, page: { kind: "sessions" }, dismissable: true, fingerprint: `fp-${n}`, ...over })

function Shell() {
  useHotkeyDispatcher({ has: () => false, open: () => undefined })
  return <Outlet />
}

/** A library with three sessions: s1 and s2 own an issue, s3 owns none. `log` records every write in order. */
function setup(initial: { live: unknown[]; dismissed: unknown[] }) {
  const log: string[] = []
  let live = initial.live as { fingerprint: string }[]
  let gone = initial.dismissed as { fingerprint: string }[]
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    const answer = (c: string, a?: unknown) => {
      const f = (a ?? {}) as { fingerprint?: string }
      if (c === "library_list_sessions") return [summary(1), summary(2), summary(3)]
      if (c === "library_issues") return { issues: live, dismissed: gone, counts: { danger: 0, warning: live.length, info: 0 }, pages: [] }
      if (c === "library_dismiss_issue") {
        log.push(`dismiss ${f.fingerprint}`)
        const hit = live.find((i) => i.fingerprint === f.fingerprint)
        if (hit) [live, gone] = [live.filter((i) => i !== hit), [...gone, hit]]
        return null
      }
      if (c === "library_restore_issue") {
        log.push(`restore ${f.fingerprint}`)
        const hit = gone.find((i) => i.fingerprint === f.fingerprint)
        if (hit) [gone, live] = [gone.filter((i) => i !== hit), [...live, hit]]
        return null
      }
      if (c === "library_list_locations" || c === "library_list_operations") return []
      return null
    }
    return withBrowse(answer)(command, fields) as never
  })
  return log
}

function renderPage() {
  const root = createRootRoute({ component: Shell })
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/sessions", component: () => <SessionsPage newProject={() => null} />, validateSearch: routeSearch("/sessions") })])
  const router = createRouter({ routeTree: tree, stringifySearch, history: createMemoryHistory({ initialEntries: ["/sessions"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return userEvent.setup()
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
  act(() => setLocale("en-GB"))
})

/** The data row of session `n`, focused. */
async function focusRow(n: number): Promise<HTMLElement> {
  await screen.findAllByRole("rowheader")
  const row = document.querySelector<HTMLElement>(`tr[data-row="s${n}"]`)!
  act(() => row.focus())
  return row
}

describe("Sessions row keys", () => {
  it("X dismisses the focused row's own issue, and U restores it", async () => {
    const log = setup({ live: [issue(1), issue(2)], dismissed: [] })
    const user = renderPage()
    await focusRow(1)
    await user.keyboard("x")
    await waitFor(() => expect(log).toEqual(["dismiss fp-1"]))
    await user.keyboard("u")
    await waitFor(() => expect(log).toEqual(["dismiss fp-1", "restore fp-1"]))
  })

  it("applies X to every selected row, and one Ctrl+Z restores them all", async () => {
    const log = setup({ live: [issue(1), issue(2)], dismissed: [] })
    const user = renderPage()
    await focusRow(1)
    await user.keyboard(" ")
    await focusRow(2)
    await user.keyboard(" ")
    await user.keyboard("x")
    await waitFor(() => expect(log.sort()).toEqual(["dismiss fp-1", "dismiss fp-2"]))
    log.length = 0
    await user.keyboard("{Control>}z{/Control}")
    await waitFor(() => expect(log.sort()).toEqual(["restore fp-1", "restore fp-2"]))
    // The batch is spent: a second Ctrl+Z writes nothing.
    await user.keyboard("{Control>}z{/Control}")
    expect(log).toHaveLength(2)
  })

  it("leaves a library-wide count the row is only a member of, and a row with no issue, alone", async () => {
    const log = setup({ live: [issue(9, { owner: { kind: "library" }, kind: "needs-calibration" })], dismissed: [] })
    const user = renderPage()
    await focusRow(3)
    await user.keyboard("x")
    await user.keyboard("u")
    expect(log).toEqual([])
  })
})
