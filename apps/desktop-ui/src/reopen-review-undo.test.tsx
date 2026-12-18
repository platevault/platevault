/**
 * Spec 063 FR-029 in the Library: Reopen review on a Ready session runs at
 * once, and its Undo notice puts the review record back with its completion time. The library host is
 * mocked as in routes.test.tsx: the review fixture answers the workspace and
 * the session reads answer intake.
 */
import "@/test/jsdom-render"
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { commandsSent, reviewHost, SESSION_ID } from "@/features/review/__fixtures__/review-host"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"

const TEST_MS = 30_000
/** Longer than the Undo toast stays up (components/ui/toast.tsx: 8 s). */
const UNDO_WINDOW_MS = 8_500
/** The completion time the reopened review record held. */
const COMPLETED_AT = "2026-12-01T10:00:00Z"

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
beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
})
afterEach(() => {
  vi.useRealTimers()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

const KEY = "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300"

function librarySession() {
  const session = { id: SESSION_ID, key: KEY, groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }
  return {
    detail: { summary: { session, locationIds: [], assetCount: 6, captureCount: 6, availability: "available", lastObservedAt: null, provisional: false, successors: [] }, assets: [], members: [], associations: [], lineage: [] },
    targetAssessments: [],
  }
}

function admission(ready: boolean) {
  const unresolved = { state: "unresolved" }
  return {
    intake: { sessionId: SESSION_ID, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: "rig-1", reviewFinished: ready, unreviewedFrames: 0, changedFrames: 0 },
    calibration: { sessionId: SESSION_ID, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
    health: { bias: "intact", dark: "intact", flat: "intact" },
    offline: [],
    blockers: ready ? [] : [{ blocker: "not_ready", readiness: "needs_review" }],
  }
}

/** A Ready session: Reopen review makes it need review, and Finish review makes it Ready again. */
function serve() {
  const review = reviewHost({ marked: 6 })
  let ready = true
  mockIPC((command, payload) => {
    if (command === "plugin:event|listen") return (payload as { handler?: unknown } | undefined)?.handler
    if (command === "plugin:event|unlisten") return null
    if (command === "library_session") return librarySession()
    if (command === "pix_session_intake") return admission(ready)
    if (command === "pix_reopen_review") {
      // The review fixture does not know this command: record it as it records the others.
      review.calls.push({ command, args: (payload ?? {}) as Record<string, unknown> })
      ready = false
      return COMPLETED_AT
    }
    if (command === "pix_restore_review") {
      review.calls.push({ command, args: (payload ?? {}) as Record<string, unknown> })
      ready = true
      return 4
    }
    if (command === "pix_finish_review") {
      review.handle(command, payload)
      ready = true
      return 5
    }
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
    if (command === "library_list_locations") return []
    if (command === "library_list_sessions") return []
    if (command === "rig_filters_get") return null
    if (command.startsWith("pix_")) return review.handle(command, payload)
    return null
  })
  return review
}

function renderSession() {
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [`/sessions/${SESSION_ID}?step=review`] }))} client={createQueryClient()} />)
  return userEvent.setup()
}

describe("Library › session Review › Reopen review (063 FR-029)", () => {
  it(
    "runs at once, and Undo restores the review record with the completion time it had",
    async () => {
      const review = serve()
      const user = renderSession()
      await user.click(await screen.findByRole("button", { name: m.stepflow_reopen_review() }, { timeout: TEST_MS }))
      expect(await screen.findByText(m.session_review_reopened_notice())).toBeInTheDocument()
      expect(screen.queryByRole("alertdialog")).toBeNull()
      expect(commandsSent(review, "pix_reopen_review").map((c) => c.args)).toEqual([{ sessionId: SESSION_ID }])

      await user.click(await screen.findByRole("button", { name: m.wrapup_undo() }))
      await waitFor(() => expect(commandsSent(review, "pix_restore_review").map((c) => c.args)).toEqual([{ sessionId: SESSION_ID, expectedGroupingRevision: 4, finishedAt: COMPLETED_AT }]), { timeout: TEST_MS })
      // Finish would stamp a new completion time: Undo never calls it.
      expect(commandsSent(review, "pix_finish_review")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "finishes nothing once the Undo notice has ended",
    async () => {
      const review = serve()
      const user = renderSession()
      await user.click(await screen.findByRole("button", { name: m.stepflow_reopen_review() }, { timeout: TEST_MS }))
      await screen.findByRole("button", { name: m.wrapup_undo() })
      await act(async () => {
        await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS)
      })
      await waitFor(() => expect(screen.queryByRole("button", { name: m.wrapup_undo() })).toBeNull())
      expect(commandsSent(review, "pix_finish_review")).toEqual([])
    },
    TEST_MS,
  )
})
