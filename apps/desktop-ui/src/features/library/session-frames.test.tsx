/**
 * The session page's Frames table: per-frame last observed, last verified and
 * the applicable quality (Changed content, Verification pending), read from the
 * session's assets and logical captures. Against a mocked library host.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { LibrarySession_Serialize, SessionAdmission_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { formatDateTime } from "@/lib/format"
import { m } from "@/lib/i18n"
import { SessionPage } from "./session-page"

const LIGHTS = "11111111-1111-1111-1111-111111111111"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const META = Object.fromEntries(["imageType", "filter", "object", "camera", "cameraId", "telescope", "exposureSeconds", "gain", "offset", "binningX", "binningY", "width", "height", "readoutMode", "setTemperatureC", "measuredTemperatureC", "dateObs", "dateLocal", "focalLengthMm", "pixelSizeUm"].map((k) => [k, null]))
const asset = (id: string, quality: string, lastObservedAt: string, lastVerifiedAt: string | null, availability = "available") => ({
  id,
  locationId: "L1",
  relativePath: path(`${id}.fits`),
  availability,
  quality,
  verificationPending: false,
  lastObservedAt,
  lastVerifiedAt,
  observed: { raw: {}, ...META },
  effective: { raw: {}, ...META },
})
const member = (id: string, applicableQuality: unknown) => ({ copies: [id], contentSha256: null, applicableQuality, copyQualities: { [id]: applicableQuality }, duplicateCandidate: false })
// Two physical copies of one capture: the capture reads `applicableQuality`, each copy its own result.
const twin = (a: string, b: string, applicableQuality: unknown, copyQualities: Record<string, unknown>) => ({ copies: [a, b], contentSha256: null, applicableQuality, copyQualities, duplicateCandidate: false })

const OBSERVED = "2026-09-12T20:00:00Z"
const VERIFIED = "2026-09-13T08:30:00Z"

const session = {
  detail: {
    summary: { session: { id: LIGHTS, key: "capture-v1|type=light|night=2026-09-12@date-loc-noon", groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }, locationIds: [], assetCount: 4, captureCount: 4, availability: "available", successors: [] },
    assets: [asset("pending", "usable", OBSERVED, VERIFIED), asset("changed", "unusable", OBSERVED, null), asset("plain", "usable", OBSERVED, VERIFIED), asset("fresh", "unreviewed", OBSERVED, null), asset("offline", "usable", OBSERVED, VERIFIED, "offline"), asset("unreadable", "unusable", OBSERVED, VERIFIED, "unreadable"), asset("copy-a", "usable", OBSERVED, VERIFIED), asset("copy-b", "unusable", OBSERVED, null)],
    members: [member("pending", { verification_pending: { previous: "usable" } }), member("changed", { changed_content: { previous: "unusable" } }), member("plain", "usable"), member("fresh", "unreviewed"), member("offline", "usable"), member("unreadable", "unusable"), twin("copy-a", "copy-b", "usable", { "copy-a": "usable", "copy-b": { changed_content: { previous: "unusable" } } })],
    associations: [],
    lineage: [],
  },
  targetAssessments: [],
} as unknown as LibrarySession_Serialize

const admission = {
  intake: { sessionId: LIGHTS, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 1 },
  calibration: { sessionId: LIGHTS, generation: 1, matchingPending: false, dark: { state: "unresolved" }, flat: { state: "unresolved" }, bias: { state: "unresolved" } },
  health: { dark: "intact", flat: "intact", bias: "intact" },
  blockers: [],
} as unknown as SessionAdmission_Serialize

function renderSession(extra?: (command: string, args: unknown) => unknown) {
  mockIPC((command, args) => {
    const answered = extra?.(command, args)
    if (answered !== undefined) return answered
    if (command === "library_session") return session
    if (command === "pix_session_intake") return admission
    if (command === "project_holding_session") return []
    if (command === "library_list_locations") return []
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

async function rowOf(file: string) {
  const cell = await screen.findByText(`${file}.fits`)
  return within(cell.closest("tr") as HTMLElement)
}

describe("Session › Frames evidence", () => {
  it("shows Verification pending with the held decision on hover", async () => {
    renderSession()
    const row = await rowOf("pending")
    expect(row.getByText(m.status_verification_pending())).toBeTruthy()
    await userEvent.hover(row.getByText(m.status_verification_pending()))
    expect(await screen.findByText(m.session_quality_was({ quality: m.status_usable() }))).toBeTruthy()
    expect(row.getByText(formatDateTime(VERIFIED))).toBeTruthy()
  })

  it("shows Changed content with no last verified time", async () => {
    renderSession()
    const row = await rowOf("changed")
    expect(row.getByText(m.status_changed_content())).toBeTruthy()
    await userEvent.hover(row.getByText(m.status_changed_content()))
    expect(await screen.findByText(m.session_quality_was({ quality: m.status_unusable() }))).toBeTruthy()
    expect(row.getByText(formatDateTime(OBSERVED))).toBeTruthy()
    expect(row.queryByText(formatDateTime(VERIFIED))).toBeNull()
  })

  it("keeps the persisted quality for a verified frame", async () => {
    renderSession()
    const row = await rowOf("plain")
    expect(row.getByText(m.status_usable())).toBeTruthy()
    expect(row.queryByText(m.status_changed_content())).toBeNull()
    expect(row.queryByText(m.status_verification_pending())).toBeNull()
  })

  it("labels an offline frame's decision as last observed, an online one not", async () => {
    renderSession()
    const offline = await rowOf("offline")
    expect(offline.getByText(m.session_quality_last_observed({ quality: m.status_usable() }))).toBeTruthy()
    expect(offline.queryByText(m.status_changed_content())).toBeNull()
    const online = await rowOf("plain")
    expect(online.getByText(m.status_usable())).toBeTruthy()
    expect(online.queryByText(m.session_quality_last_observed({ quality: m.status_usable() }))).toBeNull()
  })

  it("labels an unreadable frame's decision as last observed", async () => {
    renderSession()
    const row = await rowOf("unreadable")
    expect(row.getByText(m.session_quality_last_observed({ quality: m.status_unusable() }))).toBeTruthy()
    expect(row.queryByText(m.status_changed_content())).toBeNull()
  })

  it("reads each copy's own decision when the capture's applies to another copy", async () => {
    renderSession()
    const applies = await rowOf("copy-a")
    expect(applies.getByText(m.status_usable())).toBeTruthy()
    const changed = await rowOf("copy-b")
    expect(changed.getByText(m.status_changed_content())).toBeTruthy()
    expect(changed.queryByText(m.status_unusable())).toBeNull()
    await userEvent.hover(changed.getByText(m.status_changed_content()))
    expect(await screen.findByText(m.session_quality_was({ quality: m.status_unusable() }))).toBeTruthy()
  })

  it("labels the evidence columns", async () => {
    renderSession()
    await rowOf("plain")
    expect(screen.getAllByRole("columnheader", { name: new RegExp(m.sessions_trashed_observed()) }).length).toBeGreaterThan(0)
    expect(screen.getAllByRole("columnheader", { name: new RegExp(m.session_column_last_verified()) }).length).toBeGreaterThan(0)
  })

  it("plate-solves the selected frames and says how many were solved", async () => {
    const sent: unknown[] = []
    renderSession((command, args) => {
      if (command !== "plate_solve_frames") return undefined
      sent.push(args)
      return { solved: ["plain"], failed: ["fresh"], skipped: [], refused: null }
    })
    for (const file of ["plain", "fresh"]) await userEvent.click((await rowOf(file)).getByRole("checkbox"))
    await userEvent.click(await screen.findByRole("button", { name: m.plate_solve_action() }))
    expect(await screen.findByText(m.plate_solve_result({ solved: 1, total: 2 }))).toBeTruthy()
    expect(sent).toEqual([{ assetIds: ["plain", "fresh"] }])
  })

  it("says so when an open Project refused the result, instead of 'No solution'", async () => {
    renderSession((command) => (command === "plate_solve_frames" ? { solved: [], failed: [], skipped: [], refused: "session is held by a project" } : undefined))
    await userEvent.click((await rowOf("plain")).getByRole("checkbox"))
    await userEvent.click(await screen.findByRole("button", { name: m.plate_solve_action() }))
    expect(await screen.findByText(m.plate_solve_refused())).toBeTruthy()
    expect(screen.queryByText(m.plate_solve_none())).toBeNull()
  })
})
