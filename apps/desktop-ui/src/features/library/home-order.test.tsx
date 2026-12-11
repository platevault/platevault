/**
 * Home's section order (PRJ-FR-17a, PRJ-AC-51) over a mocked host: each
 * section's More menu moves it, the order persists per library data
 * location, Reset order restores the default, and every order fills
 * DetailPage's grid of shared rows with no empty cell.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { HomeDashboard_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { LiveAnnouncer } from "@/components/app/feedback"
import { LOCALES, m } from "@/lib/i18n"
import { HOME_SECTIONS, type HomeSectionId, homeOrderKey, parseOrder } from "./home-order"
import { HomePage } from "./home-page"

const LIBRARY_A = "/Volumes/Astro/Library A"
const LIBRARY_B = "/Volumes/Astro/Library B"

const DASHBOARD: HomeDashboard_Serialize = {
  topLine: { needsTarget: 0, notInAnyProject: 0, needsCalibration: 0 },
  actions: ["import", "new_project", "plan_tonight"],
  projects: [],
  newSessions: { needsTarget: [], notInProject: [], unreviewed: [], readyToAdd: [] },
  tonight: {
    site: null,
    timeZone: null,
    night: null,
    criteria: null,
    goals: [],
    nextGoodNight: null,
    windows: [],
    moon: null,
    darkness: null,
    method: "skymath",
    unavailableReason: "no_criteria",
  },
  targetStatus: [],
  runningWork: [],
} as unknown as HomeDashboard_Serialize

function renderHome(library: string) {
  mockIPC((command, args) => {
    if (command === "plugin:event|listen") return (args as { handler: number }).handler
    if (command === "plugin:event|unlisten") return null
    if (command === "library_data_location") return { encoding: "unix-bytes", payload: [], display: library }
    if (command === "home_dashboard") return DASHBOARD
    if (command === "planning_home_criteria") return { criteria: null, revision: 0 }
    if (command === "library_list_locations") return []
    if (command === "library_new_captures") return { locations: [] }
    if (command === "library_list_operations") return []
    if (command === "library_list_sessions") return []
    return null
  })
  const root = createRootRoute()
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/", component: HomePage })])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <LiveAnnouncer />
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return userEvent.setup()
}

const TITLES: Record<HomeSectionId, () => string> = {
  "home-ingestions": m.home_ingestions,
  "home-pending": m.home_pending_work,
  "home-open": m.home_open_work,
  "home-status": m.home_status,
  "home-tonight": m.home_tonight,
  "home-calendar": m.home_calendar,
}

const boxes = () => [...document.querySelectorAll<HTMLElement>("section[data-slot=box]")]
/** The sections in page order. */
const shownOrder = () => boxes().map((box) => box.getAttribute("aria-labelledby")!.replace(/-title$/, ""))
const boxOf = (id: HomeSectionId) => document.getElementById(`${id}-title`)!.closest<HTMLElement>("section[data-slot=box]")!
const moreOf = (id: HomeSectionId) => within(boxOf(id)).getByRole("button", { name: m.common_more() })

async function waitForOrder(order: readonly string[]) {
  await waitFor(() => expect(shownOrder()).toEqual(order))
}

/**
 * Every grid row of the shared-rows layout is full: one Box across both
 * columns, or two Boxes in columns 1 and 2; rows run 1..n with no gap.
 */
function expectFullRows() {
  const rows = new Map<number, string[]>()
  for (const box of boxes()) {
    const row = Number(box.style.getPropertyValue("--detail-row"))
    rows.set(row, [...(rows.get(row) ?? []), box.style.getPropertyValue("--detail-col")])
  }
  const numbers = [...rows.keys()].sort((a, b) => a - b)
  expect(numbers).toEqual(numbers.map((_, i) => i + 1))
  for (const cols of rows.values()) expect([...cols].sort()).toSatisfy((c: string[]) => (c.length === 1 && c[0] === "1 / -1") || (c.length === 2 && c[0] === "1" && c[1] === "2"))
}

async function moveBy(user: ReturnType<typeof userEvent.setup>, id: HomeSectionId, label: string) {
  await user.click(moreOf(id))
  await user.click(await screen.findByRole("menuitem", { name: label }))
}

const original = globalThis.ResizeObserver
beforeAll(() => {
  // The calendar's night card positioner measures its trigger; jsdom has no ResizeObserver.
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
  localStorage.clear()
  act(() => setLocale("en-GB"))
})

describe("parseOrder", () => {
  it("reads only an order that names each section once", () => {
    expect(parseOrder(["home-status", ...HOME_SECTIONS.filter((id) => id !== "home-status")])[0]).toBe("home-status")
    for (const bad of [null, "x", [], HOME_SECTIONS.slice(1), [...HOME_SECTIONS.slice(1), "home-status"], [...HOME_SECTIONS.slice(0, 5), "home-other"]]) expect(parseOrder(bad)).toEqual(HOME_SECTIONS)
  })
})

describe.each(LOCALES)("Home section order in %s", (locale) => {
  it("moves a section with the keyboard, keeps focus on it and announces where it went", async () => {
    act(() => setLocale(locale))
    const user = renderHome(LIBRARY_A)
    await waitFor(() => expect(moreOf("home-status")).toBeInTheDocument())
    moreOf("home-status").focus()
    await user.keyboard("{Enter}")
    const up = await screen.findByRole("menuitem", { name: m.plan_move_up() })
    up.focus()
    await user.keyboard("{Enter}")
    await waitForOrder(["home-ingestions", "home-pending", "home-status", "home-open", "home-tonight", "home-calendar"])
    await waitFor(() => expect(document.activeElement).toBe(moreOf("home-status")))
    await waitFor(() => expect(document.querySelector("[aria-live=polite]")!.textContent).toBe(m.home_section_moved({ section: m.home_status(), position: "3", count: "6" })))
  })

  it("keeps the order per library and Reset order restores the default", async () => {
    act(() => setLocale(locale))
    let user = renderHome(LIBRARY_A)
    await waitFor(() => expect(moreOf("home-calendar")).toBeInTheDocument())
    await user.click(moreOf("home-ingestions"))
    expect(await screen.findByRole("menuitem", { name: m.plan_move_down() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.plan_move_up() })).toBeNull()
    expect(screen.queryByRole("menuitem", { name: m.home_reset_order() })).toBeNull()
    await user.keyboard("{Escape}")
    await moveBy(user, "home-calendar", m.plan_move_up())
    const moved = ["home-ingestions", "home-pending", "home-open", "home-status", "home-calendar", "home-tonight"]
    await waitForOrder(moved)
    expect(JSON.parse(localStorage.getItem(homeOrderKey(LIBRARY_A))!)).toEqual(moved)
    cleanup()

    user = renderHome(LIBRARY_A)
    await waitForOrder(moved)
    cleanup()
    renderHome(LIBRARY_B)
    await waitFor(() => expect(moreOf("home-calendar")).toBeInTheDocument())
    expect(shownOrder()).toEqual([...HOME_SECTIONS])
    cleanup()

    user = renderHome(LIBRARY_A)
    await waitForOrder(moved)
    await moveBy(user, "home-pending", m.home_reset_order())
    await waitForOrder([...HOME_SECTIONS])
    expect(localStorage.getItem(homeOrderKey(LIBRARY_A))).toBeNull()
  })
})

describe("Home's grid for any order", () => {
  const orders: HomeSectionId[][] = [
    [...HOME_SECTIONS],
    ["home-status", "home-open", "home-tonight", "home-calendar", "home-ingestions", "home-pending"],
    ["home-open", "home-calendar", "home-pending", "home-ingestions", "home-tonight", "home-status"],
    ["home-calendar", "home-tonight", "home-open", "home-pending", "home-status", "home-ingestions"],
  ]
  it.each(orders)("fills every row with no empty cell: %s, ...", async (...order) => {
    localStorage.setItem(homeOrderKey(LIBRARY_A), JSON.stringify(order))
    renderHome(LIBRARY_A)
    await waitForOrder(order)
    for (const id of order) expect(boxOf(id)).toHaveAccessibleName(new RegExp(`^${TITLES[id]()}`))
    expectFullRows()
    // Left column first, right column second; the i-th of each share a row.
    const row = (id: HomeSectionId) => Number(boxOf(id).style.getPropertyValue("--detail-row"))
    if (order[2] !== "home-open") for (let i = 0; i < 3; i++) expect(row(order[i])).toBe(row(order[i + 3]))
  })
})
