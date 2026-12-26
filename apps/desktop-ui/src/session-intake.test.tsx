/**
 * Reopen review on a Ready session (PIX-FR-18, spec 067 T014): the intake's
 * Review step offers it; it sends `pix_reopen_review` once, after which the
 * library reads the session as needing review again, marks are accepted and
 * Finish review waits for the last Unreviewed frame. Real intake and review
 * workspace over the stand-in library host.
 */
import "@/test/jsdom-render"
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { commandsSent, reviewHost, SESSION_ID } from "@/features/review/__fixtures__/review-host"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { createAppRouter } from "@/routes"

const toasts = vi.hoisted(() => vi.fn())
vi.mock("@/components/app/feedback", async (actual) => ({ ...(await actual<typeof import("@/components/app/feedback")>()), toast: toasts }))

const TEST_MS = 20_000

;(SVGElement.prototype as unknown as { getComputedTextLength: () => number }).getComputedTextLength ??= () => 24

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    constructor(private readonly callback: ResizeObserverCallback) {}
    observe(target: Element) {
      this.callback([{ target, contentRect: { width: 1200, height: 800 } } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver)
    }
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  toasts.mockClear()
  setLocale(DEFAULT_LOCALE)
})

const KEY = "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300"

const NEXT_ID = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d"
const NEXT_KEY = "capture-v1|type=light|night=2026-09-14@date-loc-noon|filter=OIII|exposure_s=600"

function librarySession(id = SESSION_ID, key = KEY, successors: string[] = []) {
  const session = { id, key, groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }
  return {
    detail: { summary: { session, locationIds: [], assetCount: 6, captureCount: 6, availability: "available", lastObservedAt: null, provisional: false, successors }, assets: [], members: [], associations: [], lineage: [] },
    targetAssessments: [],
  }
}

function admission(ready: boolean, id = SESSION_ID, superseded = false) {
  const unresolved = { state: "unresolved" }
  return {
    intake: { sessionId: id, groupingRevision: 4, decisionRevision: 1, superseded, targetConfirmed: true, rigId: "rig-1", reviewFinished: ready, unreviewedFrames: 0, changedFrames: 0 },
    calibration: { sessionId: id, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
    health: { bias: "intact", dark: "intact", flat: "intact" },
    blockers: ready ? [] : [{ blocker: "not_ready", readiness: "needs_review" }],
  }
}

/** The library host: a reopen drops the review record, so the session reads as needing review until Finish review. */
function install(initiallyReady: boolean, { queued = false }: { queued?: boolean } = {}) {
  const review = reviewHost({ marked: 6 })
  let ready = initiallyReady
  mockIPC((command, payload) => {
    if (command === "plugin:event|listen") return (payload as { handler?: unknown } | undefined)?.handler
    if (command === "plugin:event|unlisten") return null
    const sessionId = (payload as { sessionId?: string; id?: string } | undefined)?.sessionId ?? (payload as { id?: string } | undefined)?.id
    if (command === "library_session") return sessionId === NEXT_ID ? librarySession(NEXT_ID, NEXT_KEY) : librarySession()
    // With `queued`, the library also lists a second session still needing review: the queue Finish review moves on to.
    if (command === "library_sessions_browse") {
      const rows = (queued ? [SESSION_ID, NEXT_ID] : [SESSION_ID]).map((id) => librarySession(id, id === NEXT_ID ? NEXT_KEY : KEY).detail.summary)
      return { rows, total: rows.length, groups: [], facets: { status: { all: 0, needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }, rig: [], withIssues: 0 }, next: null }
    }
    if (command === "pix_session_intake") return sessionId === NEXT_ID ? admission(false, NEXT_ID) : admission(ready)
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
    if (command === "library_list_locations" || command === "library_list_sessions") return []
    if (command === "rig_filters_get") return null
    if (command === "pix_reopen_review") {
      review.calls.push({ command, args: (payload ?? {}) as Record<string, unknown> })
      ready = false
      return { id: "00000000-0000-4000-8000-000000000005", store: "library", entity: `session-review/${SESSION_ID}`, afterVersion: 1 }
    }
    if (command === "pix_finish_review") {
      const done = review.handle(command, payload)
      ready = true
      return done
    }
    if (command.startsWith("pix_")) return review.handle(command, payload)
    return null
  })
  return review
}

function openReviewStep() {
  const router = createAppRouter(createMemoryHistory({ initialEntries: [`/sessions/${SESSION_ID}?step=review`] }))
  render(<AppRoot router={router} client={createQueryClient()} />)
}

const caption = () => document.querySelector('[data-workspace-pane="current"]')?.textContent ?? ""
const press = (key: string, init: { mod?: boolean } = {}) =>
  act(() => {
    fireEvent.keyDown(document.activeElement ?? document.body, { key, metaKey: init.mod ?? false })
  })

describe("Reopen review on a Ready session", () => {
  it("offers Reopen review on a Ready session, sends pix_reopen_review once, and then accepts a U mark", async () => {
    const review = install(true)
    openReviewStep()
    await waitFor(() => expect(caption()).toContain("M42_Ha_300s_0001.fits"), { timeout: TEST_MS })
    // Before reopen the workspace is read-only: U sends no mark.
    press("u")
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 500))
    })
    expect(commandsSent(review, "pix_session_review_mark")).toEqual([])
    fireEvent.click(await screen.findByRole("button", { name: "Reopen review" }))
    await waitFor(() => expect(commandsSent(review, "pix_reopen_review").map((c) => c.args)).toEqual([{ sessionId: SESSION_ID, expectedGroupingRevision: 4 }]), { timeout: TEST_MS })
    // The library now reads the session as needing review: the offer is gone.
    await waitFor(() => expect(screen.queryByRole("button", { name: "Reopen review" })).toBeNull(), { timeout: TEST_MS })
    press("u")
    await waitFor(() => expect(commandsSent(review, "pix_session_review_mark").map((c) => (c.args.mark as { quality: string }).quality)).toEqual(["unreviewed"]), { timeout: TEST_MS })
    expect(commandsSent(review, "pix_reopen_review")).toHaveLength(1)
  }, 4 * TEST_MS)

  it("keeps Finish review unavailable and names the count while a frame is Unreviewed, then finishes", async () => {
    const review = install(true)
    openReviewStep()
    await waitFor(() => expect(caption()).toContain("M42_Ha_300s_0001.fits"), { timeout: TEST_MS })
    fireEvent.click(await screen.findByRole("button", { name: "Reopen review" }))
    await waitFor(() => expect(screen.queryByRole("button", { name: "Reopen review" })).toBeNull(), { timeout: TEST_MS })
    press("u")
    const finish = await screen.findByRole("button", { name: "Finish review" })
    await waitFor(() => expect(finish).toHaveAccessibleDescription(/1 frame unreviewed/), { timeout: TEST_MS })
    press("Enter", { mod: true })
    expect(commandsSent(review, "pix_finish_review")).toEqual([])
    // U advanced to frame 2; go back and mark frame 1 Usable.
    press("k")
    await waitFor(() => expect(caption()).toContain("M42_Ha_300s_0001.fits"), { timeout: TEST_MS })
    press("p")
    await waitFor(() => expect(finish).not.toHaveAttribute("aria-describedby"), { timeout: TEST_MS })
    press("Enter", { mod: true })
    await waitFor(() => expect(commandsSent(review, "pix_finish_review")).toHaveLength(1), { timeout: TEST_MS })
  }, 4 * TEST_MS)

  it("offers Reopen review again when a session finished from Needs review is revisited", async () => {
    const review = install(false)
    const router = createAppRouter(createMemoryHistory({ initialEntries: [`/sessions/${SESSION_ID}?step=review`] }))
    render(<AppRoot router={router} client={createQueryClient()} />)
    await waitFor(() => expect(caption()).toContain("M42_Ha_300s_0001.fits"), { timeout: TEST_MS })
    expect(screen.queryByRole("button", { name: "Reopen review" })).toBeNull()
    press("Enter", { mod: true })
    await waitFor(() => expect(commandsSent(review, "pix_finish_review")).toHaveLength(1), { timeout: TEST_MS })
    await act(async () => {
      await router.navigate({ to: "/sessions/$sessionId", params: { sessionId: SESSION_ID }, search: { step: "review" } })
    })
    expect(await screen.findByRole("button", { name: "Reopen review" }, { timeout: TEST_MS })).toBeTruthy()
    // Revisited Ready session: U must stay read-only until Reopen review is pressed.
    press("u")
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 500))
    })
    expect(commandsSent(review, "pix_session_review_mark")).toEqual([])
    fireEvent.click(await screen.findByRole("button", { name: "Reopen review" }))
    await waitFor(() => expect(screen.queryByRole("button", { name: "Reopen review" })).toBeNull(), { timeout: TEST_MS })
    press("u")
    await waitFor(() => expect(commandsSent(review, "pix_session_review_mark")).toHaveLength(1), { timeout: TEST_MS })
  }, 4 * TEST_MS)

  it("keeps a superseded session on its detail with the successor link instead of a review error", async () => {
    const review = install(true)
    const base = librarySession(SESSION_ID, KEY, ["00000000-0000-4000-8000-0000000000aa"])
    mockIPC((command, payload) => {
      if (command === "plugin:event|listen") return (payload as { handler?: unknown } | undefined)?.handler
      if (command === "plugin:event|unlisten") return null
      if (command === "library_session") return base
      if (command === "pix_session_intake") return admission(true, SESSION_ID, true)
      if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      if (command === "library_list_locations" || command === "library_list_sessions") return []
      if (command === "rig_filters_get") return null
      return null
    })
    openReviewStep()
    expect(await screen.findByText("A regroup replaced this session", {}, { timeout: TEST_MS })).toBeTruthy()
    expect(screen.queryByText(/invalid values/i)).toBeNull()
    expect(commandsSent(review, "pix_session_review_frames")).toEqual([])
  }, 4 * TEST_MS)
})

describe("Finish review toast (F-39)", () => {
  it("names the next session in a toast and opens it when another session needs review", async () => {
    install(false, { queued: true })
    const router = createAppRouter(createMemoryHistory({ initialEntries: [`/sessions/${SESSION_ID}?step=review`] }))
    render(<AppRoot router={router} client={createQueryClient()} />)
    await waitFor(() => expect(caption()).toContain("M42_Ha_300s_0001.fits"), { timeout: TEST_MS })
    expect(toasts).not.toHaveBeenCalled()
    press("Enter", { mod: true })
    await waitFor(() => expect(router.state.location.pathname).toBe(`/sessions/${NEXT_ID}`), { timeout: TEST_MS })
    expect(toasts).toHaveBeenCalledTimes(1)
    const message = (toasts.mock.calls[0]![0] as { message: string }).message
    expect(message).toContain("OIII")
    expect(message).toContain("14 Sep")
  }, 4 * TEST_MS)

  it("shows no toast and returns to the list when no other session needs review", async () => {
    const review = install(false)
    const router = createAppRouter(createMemoryHistory({ initialEntries: [`/sessions/${SESSION_ID}?step=review`] }))
    render(<AppRoot router={router} client={createQueryClient()} />)
    await waitFor(() => expect(caption()).toContain("M42_Ha_300s_0001.fits"), { timeout: TEST_MS })
    press("Enter", { mod: true })
    await waitFor(() => expect(commandsSent(review, "pix_finish_review")).toHaveLength(1), { timeout: TEST_MS })
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions"), { timeout: TEST_MS })
    expect(toasts).not.toHaveBeenCalled()
  }, 4 * TEST_MS)
})
