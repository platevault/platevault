/**
 * axe-core over the rebuilt frontend's main routes, rendered through the real
 * router and app root against an empty library host. A page is judged once it
 * has loaded (no `data-pending` stand-in left, a heading drawn). Serious and
 * critical violations fail the run. Colour contrast is not judged here (see
 * ./axe.ts): the real-webview scan (`window.__PV_E2E__.axe()`) covers it.
 */
import "./jsdom-render"
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { createAppRouter } from "@/routes"
import { axeBlockingViolations } from "./axe"
import { browseReply } from "./browse-host"

const ROUTES = [
  "/",
  "/sessions",
  "/projects",
  "/targets",
  "/calibration",
  "/activity",
  "/settings/appearance",
  "/settings/help",
  "/settings/locations",
  "/settings/equipment",
  "/settings/matching",
  "/settings/naming",
  "/settings/sites",
  "/settings/targets",
  "/settings/goal-templates",
  "/settings/applications",
  "/settings/updates",
  "/settings/about",
]

/** An empty library: every list is empty and every other command answers nothing. */
function installEmptyHost() {
  mockIPC((command, payload) => {
    if (command === "plugin:event|listen") return (payload as { handler?: unknown } | undefined)?.handler
    if (command === "plugin:event|unlisten") return null
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
    if (command === "library_sessions_browse") return browseReply([])
    if (command === "library_list_locations" || command === "library_list_sessions") return []
    return null
  })
}

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("main routes under axe", () => {
  it("reports a serious violation on a rendered route, so a clean result means the rules ran", async () => {
    installEmptyHost()
    const router = createAppRouter(createMemoryHistory({ initialEntries: ["/activity"] }))
    const { container } = render(<AppRoot router={router} client={createQueryClient()} />)
    await waitFor(() => expect(container.querySelector("h1, h2")).not.toBeNull(), { timeout: 10_000 })
    const unnamed = Object.assign(document.createElement("button"), { type: "button" })
    container.append(unnamed)
    expect(await axeBlockingViolations(document.body)).toEqual([expect.stringMatching(/^\[critical\] button-name /)])
    unnamed.remove()
  }, 30_000)

  it.each(ROUTES)("%s has no serious or critical violation", async (path) => {
    installEmptyHost()
    const router = createAppRouter(createMemoryHistory({ initialEntries: [path] }))
    const { container } = render(<AppRoot router={router} client={createQueryClient()} />)
    // The page, not the shell around it or its loading stand-in, is what is judged.
    await waitFor(() => expect(router.state.location.pathname).toBe(path), { timeout: 10_000 })
    await waitFor(() => expect(container.querySelector("h1, h2")).not.toBeNull(), { timeout: 10_000 })
    await waitFor(() => expect(container.querySelector("[data-pending]")).toBeNull(), { timeout: 10_000 })
    expect(await axeBlockingViolations(document.body)).toEqual([])
  }, 30_000)
})
