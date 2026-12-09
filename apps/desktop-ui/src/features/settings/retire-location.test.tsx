/**
 * Retire location review (J28 S11-S14, LIB-FR-15, LIB-AC-16) over a stateful
 * mocked library host: the review names the location, root, availability,
 * sessions, copies and Projects and says no file changes; a pinned
 * calibration file blocks it; a stale review is refused and read again; Retire
 * runs only from a fresh review; Cancel retires nothing.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { RetireReview } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, location, nativePath, refusal, scan, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000
const KEY = (night: string) => `capture-v1|type=light|night=${night}@x|filter=Ha|exposure_s=300`

const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})
afterEach(() => {
  vi.restoreAllMocks()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

function review(over: Partial<RetireReview> = {}): RetireReview {
  return {
    id: "rev-1",
    locationId: "loc-a",
    locationName: "NGC7000",
    root: nativePath("/Astro/NGC7000"),
    availability: "offline",
    expectedRevision: 1,
    assets: [1, 2, 3].map((n) => ({ assetId: `a${n}`, relativePath: nativePath(`f${n}.fits`) })) as RetireReview["assets"],
    sessions: [
      { sessionId: "s1", groupingRevision: 1, assetIds: ["a1", "a2"] },
      { sessionId: "s2", groupingRevision: 1, assetIds: ["a3"] },
    ],
    references: [],
    projects: [{ projectId: "p1", name: "NGC 7000 HOO", lifecycle: "archived" }],
    blocked: [],
    consulted: [],
    statement: "Retiring deletes, moves or modifies no file.",
    ...over,
  }
}

/** The settings host plus the review commands; `reviews` is answered in order, the last one repeating. `retires` records each Retire sent. */
function serve(reviews: RetireReview[], opts: { stale?: boolean } = {}) {
  const host = settingsHost(catalog({ locations: [location("loc-a", "NGC7000", "captures", { availability: "offline" })], scans: [scan("scan-1", "loc-a")] }))
  const retires: Record<string, unknown>[] = []
  let asked = 0
  let stale = opts.stale ?? false
  mockIPC((command, args) => {
    if (command === "library_review_retire_location") return reviews[Math.min(asked++, reviews.length - 1)]
    if (command === "library_retire_location") {
      retires.push((args ?? {}) as Record<string, unknown>)
      if (stale) {
        stale = false
        throw refusal("conflict", "review", 2)
      }
      return { ...host.state.locations[0]!.location, lifecycle: "retired" }
    }
    if (command === "library_session") {
      const id = (args as { sessionId: string }).sessionId
      return { detail: { summary: { session: { id, key: KEY(id === "s1" ? "2026-09-18" : "2026-09-28"), framing: null } } } }
    }
    return host.handler(command, args)
  })
  return { host, retires, asked: () => asked }
}

async function open() {
  const history = createMemoryHistory({ initialEntries: ["/settings/locations"] })
  const user = userEvent.setup()
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  const row = (await screen.findByRole("rowheader", { name: "NGC7000" })).closest("tr") as HTMLElement
  await user.click(within(row).getByRole("button", { name: new RegExp("NGC7000") }))
  await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.location_retire()}`) }))
  const dialog = await screen.findByRole("dialog")
  return { user, dialog }
}

/** After a refusal the dialog's action reads Retry. */
const retireButton = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: new RegExp(`^(${m.location_retire()}|${m.verb_retry()})$`) })

describe("Retire location review", () => {
  it(
    "names the location, root, availability, sessions, copies and Projects, and says no file changes (S11)",
    async () => {
      const { retires } = serve([review()])
      const { dialog } = await open()
      expect(await within(dialog).findByText("/Astro/NGC7000")).toBeInTheDocument()
      expect(within(dialog).getByText(m.status_offline())).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_sessions_count({ count: 2, n: "2" }))).toBeInTheDocument()
      expect(await within(dialog).findByText(/18 Sep · Ha · 300 s/)).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_copies_count({ count: 3, n: "3" }))).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_retire_project_state({ name: "NGC 7000 HOO", state: m.status_archived() }))).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_no_file_changes())).toBeInTheDocument()
      // Nothing is retired before confirmation.
      expect(retires).toEqual([])
    },
    TEST_MS,
  )

  it(
    "retires at the review's id and revision once, then closes (S12)",
    async () => {
      const { retires } = serve([review({ id: "rev-9", expectedRevision: 7 })])
      const { user, dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(retireButton(dialog))
      await waitFor(() => expect(retires).toEqual([{ reviewId: "rev-9", locationId: "loc-a", expectedRevision: 7 }]))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    },
    TEST_MS,
  )

  it(
    "refuses a stale review, says a new review is needed, and retires only from the fresh one (S11a)",
    async () => {
      const { retires, asked } = serve([review({ id: "rev-1" }), review({ id: "rev-2", availability: "offline", expectedRevision: 2 })], { stale: true })
      const { user, dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(retireButton(dialog))
      expect(await within(dialog).findByText(m.location_retire_stale({ name: "NGC7000" }))).toBeInTheDocument()
      // The dialog stays open and reads the review again; nothing is retired from the old one.
      await waitFor(() => expect(asked()).toBe(2))
      expect(retires).toEqual([{ reviewId: "rev-1", locationId: "loc-a", expectedRevision: 1 }])
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(retireButton(dialog))
      await waitFor(() => expect(retires.at(-1)).toEqual({ reviewId: "rev-2", locationId: "loc-a", expectedRevision: 2 }))
    },
    TEST_MS,
  )

  it(
    "blocks Retire while a session pins calibration here, naming the session and its Projects (S14)",
    async () => {
      const projects = [
        { projectId: "p1", name: "NGC 7000 HOO", lifecycle: "archived" as const },
        { projectId: "p2", name: "NGC 7000 Ha deep", lifecycle: "open" as const },
      ]
      const { retires } = serve([review({ projects, blocked: [{ reason: "pinned_calibration", sessionId: "s2", captureKey: KEY("2026-09-28"), kinds: ["dark"], projects }] })])
      const { user, dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      expect(within(dialog).getByText(m.location_retire_pinned({ count: 1, n: "1" }))).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_retire_projects_count({ count: 2, n: "2" }))).toBeInTheDocument()
      const pinned = await within(dialog).findByText(/28 Sep · Ha · 300 s.* pins calibration here/)
      expect(pinned.textContent).toContain("NGC 7000 HOO")
      expect(pinned.textContent).toContain("NGC 7000 Ha deep")
      expect(retireButton(dialog)).toHaveAttribute("aria-disabled", "true")
      await user.click(retireButton(dialog))
      expect(retires).toEqual([])
    },
    TEST_MS,
  )

  it(
    "Cancel closes the review and retires nothing",
    async () => {
      const { retires } = serve([review()])
      const { user, dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      expect(retires).toEqual([])
      expect(await screen.findByRole("rowheader", { name: "NGC7000" })).toBeInTheDocument()
    },
    TEST_MS,
  )
})
