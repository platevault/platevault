/**
 * The session page's Reveal command (J04 S6): one entry that selects the first
 * frame's file in the file manager, or the owning root folder when that frame
 * is missing. Against a mocked library host.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { LibrarySession_Serialize, SessionAdmission_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { SessionPage } from "./session-page"

const LIGHTS = "11111111-1111-1111-1111-111111111111"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const META = Object.fromEntries(["imageType", "filter", "object", "camera", "cameraId", "telescope", "exposureSeconds", "gain", "offset", "binningX", "binningY", "width", "height", "readoutMode", "setTemperatureC", "measuredTemperatureC", "dateObs", "dateLocal", "focalLengthMm", "pixelSizeUm"].map((k) => [k, null]))
const asset = (id: string, locationId: string, relative: string, availability = "available") => ({ id, locationId, relativePath: path(relative), availability, quality: "unreviewed", observed: { raw: {}, ...META }, effective: { raw: {}, ...META } })
const location = (id: string, root: string, availability = "available") => ({ location: { id, name: id, path: path(root), role: "captures", lifecycle: "active", availability }, failure: null })

function sessionOf(assets: unknown[], availability = "available") {
  return {
    detail: {
      summary: { session: { id: LIGHTS, key: "capture-v1|type=light|night=2026-09-12@date-loc-noon", groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }, locationIds: [], assetCount: assets.length, captureCount: assets.length, availability, successors: [] },
      assets,
      members: [],
      associations: [],
      lineage: [],
    },
    targetAssessments: [],
  } as unknown as LibrarySession_Serialize
}

const admission = {
  intake: { sessionId: LIGHTS, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 },
  calibration: { sessionId: LIGHTS, generation: 1, matchingPending: false, dark: { state: "unresolved" }, flat: { state: "unresolved" }, bias: { state: "unresolved" } },
  health: { dark: "intact", flat: "intact", bias: "intact" },
  blockers: [],
} as unknown as SessionAdmission_Serialize

function renderSession(session: LibrarySession_Serialize, locations: unknown[], reveal: () => unknown = () => "target") {
  const revealed: { path: { display: string; payload: number[] } }[] = []
  mockIPC((command, args) => {
    if (command === "library_session") return session
    if (command === "pix_session_intake") return admission
    if (command === "project_holding_session") return []
    if (command === "library_list_locations") return locations
    if (command === "library_reveal") {
      revealed.push(args as never)
      return reveal()
    }
    return null
  })
  const root = createRootRoute()
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId", component: () => <SessionPage review={() => null} /> })])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: [`/sessions/${LIGHTS}`] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return revealed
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

async function openMenu(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: new RegExp(m.session_label()) }))
}

describe("Session › Reveal (J04 S6)", () => {
  it("selects the first frame file", async () => {
    const user = userEvent.setup()
    const revealed = renderSession(sessionOf([asset("a1", "L1", "NGC 7000/2026-09-12/a1.fits"), asset("a2", "L1", "NGC 7000/2026-09-12/a2.fits")]), [location("L1", "/Volumes/Captures")])
    await openMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: m.session_reveal() }))
    await waitFor(() => expect(revealed).toHaveLength(1))
    const sent = revealed[0]!.path
    expect(sent.display).toBe("/Volumes/Captures/NGC 7000/2026-09-12/a1.fits")
    expect(new TextDecoder().decode(new Uint8Array(sent.payload))).toBe("/Volumes/Captures/NGC 7000/2026-09-12/a1.fits")
  })

  it("selects a top-level frame file", async () => {
    const user = userEvent.setup()
    const revealed = renderSession(sessionOf([asset("a1", "L1", "a1.fits")]), [location("L1", "/Volumes/Captures")])
    await openMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: m.session_reveal() }))
    await waitFor(() => expect(revealed.map((r) => r.path.display)).toEqual(["/Volumes/Captures/a1.fits"]))
  })

  it("offers one Reveal for a session spanning two folders, selecting the first frame's", async () => {
    const user = userEvent.setup()
    const revealed = renderSession(sessionOf([asset("a1", "L1", "n1/a1.fits"), asset("a2", "L2", "n1/a2.fits"), asset("a3", "L1", "n1/a3.fits")]), [location("L1", "/Volumes/A"), location("L2", "/Volumes/B")])
    await openMenu(user)
    const items = await screen.findAllByRole("menuitem", { name: new RegExp(m.session_reveal()) })
    expect(items).toHaveLength(1)
    await user.click(items[0]!)
    await waitFor(() => expect(revealed.map((r) => r.path.display)).toEqual(["/Volumes/A/n1/a1.fits"]))
  })

  it.each(["offline", "identity_conflict"])("offers no Reveal when the root is %s", async (availability) => {
    const user = userEvent.setup()
    renderSession(sessionOf([asset("a1", "L1", "n1/a1.fits")]), [location("L1", "/Volumes/Captures", availability)])
    await openMenu(user)
    expect(screen.queryByRole("menuitem", { name: m.session_reveal() })).toBeNull()
  })

  it("selects the owning root when the first frame is missing", async () => {
    const user = userEvent.setup()
    const revealed = renderSession(sessionOf([asset("a1", "L1", "n1/a1.fits", "missing")]), [location("L1", "/Volumes/Captures")])
    await openMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: m.session_reveal() }))
    await waitFor(() => expect(revealed.map((r) => r.path.display)).toEqual(["/Volumes/Captures"]))
  })

  it("shows the failure when the file is gone after the page rendered", async () => {
    const user = userEvent.setup()
    const failure = { code: "not_found", identity: null, scope: null, retry: "none", currentRevision: null, successors: [] }
    renderSession(
      sessionOf([asset("a1", "L1", "n1/a1.fits")]),
      [location("L1", "/Volumes/Captures")],
      () => {
        throw failure
      },
    )
    await openMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: m.session_reveal() }))
    expect(await screen.findByText(m.action_failure_not_found())).toBeInTheDocument()
  })

  it("shows the failure when the file manager helper fails", async () => {
    const user = userEvent.setup()
    const failure = { code: "source_unavailable", identity: null, scope: null, retry: "none", currentRevision: null, successors: [] }
    renderSession(
      sessionOf([asset("a1", "L1", "n1/a1.fits")]),
      [location("L1", "/Volumes/Captures")],
      () => {
        throw failure
      },
    )
    await openMenu(user)
    await user.click(await screen.findByRole("menuitem", { name: m.session_reveal() }))
    expect(await screen.findByText(m.action_failure_source_unavailable())).toBeInTheDocument()
  })

  it("offers no Reveal for a Trashed session", async () => {
    renderSession(sessionOf([asset("a1", "L1", "n1/a1.fits")], "trashed"), [location("L1", "/Volumes/Captures")])
    await screen.findByText(m.session_intake())
    expect(screen.queryByRole("button", { name: new RegExp(m.session_label()) })).toBeNull()
    expect(screen.queryByRole("menuitem", { name: m.session_reveal() })).toBeNull()
  })

  it("offers only Reveal for a superseded session", async () => {
    const user = userEvent.setup()
    const replaced = sessionOf([asset("a1", "L1", "n1/a1.fits")])
    replaced.detail.summary.successors = ["22222222-2222-2222-2222-222222222222"]
    renderSession(replaced, [location("L1", "/Volumes/Captures")])
    await openMenu(user)
    expect(await screen.findByRole("menuitem", { name: m.session_reveal() })).toBeInTheDocument()
    expect(screen.getAllByRole("menuitem")).toHaveLength(1)
  })

  it("offers no Reveal for a session without frames", async () => {
    const user = userEvent.setup()
    renderSession(sessionOf([]), [location("L1", "/Volumes/Captures")])
    await openMenu(user)
    expect(screen.queryByRole("menuitem", { name: m.session_reveal() })).toBeNull()
  })
})
