/**
 * `?rig=` on the app's own router (astro_plan-wt3qh): the strict-search redirect
 * must treat a list of one, which the URL writes as a single `rig=` and reads
 * back as one value, as the URL it already is. Before the fix every `?rig=` URL
 * redirected to itself until the router gave up ("Too many redirects") and the
 * shell showed its error page.
 */
import "@/test/jsdom-render"
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { SessionRig } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { browseReply } from "@/test/browse-host"

const RED: SessionRig = { equipmentId: "11111111-1111-4111-8111-111111111111", name: "RedCat 51" }
const ESP: SessionRig = { equipmentId: "22222222-2222-4222-8222-222222222222", name: "Esprit 100" }

afterEach(() => {
  cleanup()
  clearMocks()
})

/** The shell's reads around the page, and a browse whose Rig facet lists both rigs and No rig. */
function host() {
  const facets = {
    status: { all: 0, needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 },
    rig: [
      { equipmentId: ESP.equipmentId, name: ESP.name, count: 3 },
      { equipmentId: RED.equipmentId, name: RED.name, count: 7 },
      { equipmentId: null, name: null, count: 2 },
    ],
    withIssues: 0,
    quality: { unreviewed: 0, usable: 0, unusable: 0 },
  }
  mockIPC((command) => {
    if (command === "library_sessions_browse") return browseReply([], { facets } as never)
    if (command === "library_list_locations") return []
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
    if (command === "plugin:event|listen") return 0
    return null
  })
}

describe("?rig= on the app router (EQB-AC-01, -04, -06, -13)", () => {
  it.each([
    [`/sessions?rig=${RED.equipmentId}`, RED.equipmentId, `Rig: ${RED.name}`],
    ["/sessions?rig=none", "none", `Rig: ${m.session_no_rig()}`],
    [`/sessions?rig=${RED.equipmentId}&rig=${ESP.equipmentId}&group=rig`, [RED.equipmentId, ESP.equipmentId], null],
  ])("%s opens the Sessions page with the rig kept in the URL", async (url, rig, chip) => {
    host()
    const router = createAppRouter(createMemoryHistory({ initialEntries: [url] }))
    render(<AppRoot router={router} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { name: m.nav_sessions() })).toBeInTheDocument()
    if (chip) expect(await screen.findByText(chip)).toBeInTheDocument()
    expect(screen.queryByText(m.shell_error_title())).toBeNull()
    expect(router.state.location.pathname).toBe("/sessions")
    expect(router.state.location.search.rig).toEqual(rig)
  })
})
