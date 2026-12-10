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
import { locationsQuery } from "./queries"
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

/** The settings host plus the review commands; `reviews` is answered in order, the last one repeating (`"fail"` refuses the read). `unique` gives each answer a fresh id, as the library does. `retires` records each Retire sent. */
function serve(reviews: (RetireReview | "fail")[], opts: { stale?: boolean; unique?: boolean; onReview?: (n: number, host: ReturnType<typeof settingsHost>) => void } = {}) {
  const host = settingsHost(catalog({ locations: [location("loc-a", "NGC7000", "captures", { availability: "offline" })], scans: [scan("scan-1", "loc-a")] }))
  const retires: Record<string, unknown>[] = []
  let asked = 0
  let stale = opts.stale ?? false
  const order: string[] = []
  mockIPC((command, args) => {
    order.push(command)
    if (command === "library_review_retire_location") {
      const n = asked++
      opts.onReview?.(n, host)
      const answer = reviews[Math.min(n, reviews.length - 1)]!
      if (answer === "fail") throw refusal("not_found")
      return opts.unique ? { ...answer, id: `${answer.id}-${n}` } : answer
    }
    if (command === "library_retire_location") {
      retires.push((args ?? {}) as Record<string, unknown>)
      if (stale) {
        stale = false
        throw refusal("conflict", "review", 2)
      }
      const retired = { ...host.state.locations[0]!.location, lifecycle: "retired" as const }
      host.state.locations = host.state.locations.map((l, i) => (i === 0 ? { ...l, location: retired } : l))
      return retired
    }
    if (command === "library_session") {
      const id = (args as { sessionId: string }).sessionId
      return { detail: { summary: { session: { id, key: KEY(id === "s1" ? "2026-09-18" : "2026-09-28"), framing: null } } } }
    }
    return host.handler(command, args)
  })
  return { host, retires, asked: () => asked, order }
}

async function open(client = createQueryClient()) {
  const history = createMemoryHistory({ initialEntries: ["/settings/locations"] })
  const user = userEvent.setup()
  render(<AppRoot router={createAppRouter(history)} client={client} />)
  const row = (await screen.findByRole("rowheader", { name: "NGC7000" })).closest("tr") as HTMLElement
  await user.click(within(row).getByRole("button", { name: new RegExp("NGC7000") }))
  await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.location_retire()}`) }))
  const dialog = await screen.findByRole("dialog")
  return { user, dialog }
}

/** The dialog's own action: Retire, or Retry after a refusal. */
const retireButton = (dialog: HTMLElement) => dialog.querySelector<HTMLElement>('[data-action="retire-location"]')!

/** The value cell of the review's View entries row. */
const viewEntriesCell = (dialog: HTMLElement) => within(dialog).getByText(m.location_retire_view_entries()).closest("div")!.querySelector("dd") as HTMLElement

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
    "names each copy's path and the Projects that reference it, and says View entries are not checked (S11)",
    async () => {
      const assets = [
        { assetId: "a1", relativePath: nativePath("2026-09-18/light_001.fits") },
        { assetId: "a2", relativePath: nativePath("2026-09-28/light_002.fits") },
      ] as RetireReview["assets"]
      const references = [{ kind: "project" as const, id: "p1", name: "NGC 7000 HOO", revision: 3, assetIds: ["a1"] }]
      serve([review({ assets, references, consulted: ["project"] })])
      const { dialog } = await open()
      const first = await within(dialog).findByText(/2026-09-18\/light_001\.fits/)
      expect(first.closest("li")?.textContent).toContain("NGC 7000 HOO")
      const second = within(dialog).getByText(/2026-09-28\/light_002\.fits/)
      expect(second.closest("li")?.textContent).not.toContain("NGC 7000 HOO")
      expect(second.closest("li")?.textContent).toContain(m.location_retire_pin_no_project())
      expect(within(dialog).getByText(m.location_retire_view_entries_unchecked())).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "lists each View entry by its own View path and Project, one per entry (S11)",
    async () => {
      const assets = [
        { assetId: "a1", relativePath: nativePath("2026-09-18/light_001.fits") },
        { assetId: "a2", relativePath: nativePath("2026-09-28/light_002.fits") },
      ] as RetireReview["assets"]
      const entries = [
        { assetId: "a2", path: nativePath("NIGHT_2026-09-28/Lights/Ha_300s/light_002-9c7458b8.fits") },
        { assetId: "a2", path: nativePath("Extra/light_002.fits") },
      ] as RetireReview["references"][number]["entries"]
      const references = [
        { kind: "project" as const, id: "p1", name: "NGC 7000 HOO", revision: 3, assetIds: ["a1", "a2"], entries: [] },
        { kind: "view" as const, id: "p1", name: "NGC 7000 HOO", revision: 2, assetIds: ["a2"], entries },
      ]
      serve([review({ assets, references, consulted: ["project", "calibration", "view"] })])
      const { dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      const cell = viewEntriesCell(dialog)
      const items = within(cell).getAllByRole("listitem")
      expect(items.map((li) => li.textContent)).toEqual([
        m.location_retire_view_entry({ path: "NIGHT_2026-09-28/Lights/Ha_300s/light_002-9c7458b8.fits", project: "NGC 7000 HOO" }),
        m.location_retire_view_entry({ path: "Extra/light_002.fits", project: "NGC 7000 HOO" }),
      ])
      expect(within(cell).queryByText(/2026-09-28\/light_002\.fits/)).toBeNull()
      expect(within(dialog).queryByText(m.location_retire_view_entries_unchecked())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "never sends a review whose refresh failed: it shows the failure, offers Retry, and Enter on Retire sends nothing (S11)",
    async () => {
      const { retires, asked } = serve([review({ consulted: ["project", "calibration", "view"] }), "fail"])
      const client = createQueryClient()
      const { user, dialog } = await open(client)
      await waitFor(() => expect(viewEntriesCell(dialog).textContent).toBe(m.location_retire_view_entries_none()))
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await act(() => client.invalidateQueries({ queryKey: ["library", "libraryReviewRetireLocation"] }))
      await waitFor(() => expect(asked()).toBe(2))
      await waitFor(() => expect(viewEntriesCell(dialog).textContent).toBe(m.home_read_failed()))
      expect(within(dialog).queryByText(m.location_retire_view_entries_none())).toBeNull()
      expect(retireButton(dialog)).toHaveAttribute("aria-disabled", "true")
      retireButton(dialog).focus()
      await user.keyboard("{Enter}")
      expect(retires).toEqual([])
      const retry = within(within(dialog).getByRole("alert")).getByRole("button", { name: m.verb_retry() })
      await user.click(retry)
      await waitFor(() => expect(asked()).toBe(3))
    },
    TEST_MS,
  )

  it(
    "says None for View entries when Views were read and none places a copy (S11)",
    async () => {
      const references = [{ kind: "project" as const, id: "p1", name: "NGC 7000 HOO", revision: 3, assetIds: ["a1"] }]
      serve([review({ references, consulted: ["project", "calibration", "view"] })])
      const { dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      expect(viewEntriesCell(dialog).textContent).toBe(m.location_retire_view_entries_none())
      expect(within(dialog).queryByText(m.location_retire_view_entries_unchecked())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "says the View entries couldn't be read when the review fails, and offers no Retire",
    async () => {
      const { retires } = serve(["fail"])
      const { user, dialog } = await open()
      await waitFor(() => expect(retireButton(dialog)).toHaveAttribute("aria-disabled", "true"))
      await waitFor(() => expect(viewEntriesCell(dialog).textContent).toBe(m.home_read_failed()))
      const cell = viewEntriesCell(dialog)
      expect(within(cell).queryAllByRole("listitem")).toEqual([])
      await user.click(retireButton(dialog))
      expect(retires).toEqual([])
    },
    TEST_MS,
  )

  it(
    "keeps a refused review ineligible when reading a new one fails (S11a)",
    async () => {
      const { retires, asked } = serve([review({ id: "rev-1" }), "fail"], { stale: true })
      const { user, dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(retireButton(dialog))
      expect(await within(dialog).findByText(m.location_retire_stale({ name: "NGC7000" }))).toBeInTheDocument()
      await waitFor(() => expect(asked()).toBeGreaterThanOrEqual(2))
      await new Promise((resolve) => setTimeout(resolve, 300))
      expect(retireButton(dialog)).toHaveAttribute("aria-disabled", "true")
      await user.click(retireButton(dialog))
      expect(retires).toHaveLength(1)
      expect(screen.getByRole("dialog")).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "reads the row again once when the review's availability differs, then stops asking (S11a)",
    async () => {
      const { order, asked, retires } = serve([review({ availability: "available" })], { unique: true })
      const { user, dialog } = await open()
      expect(await within(dialog).findByText(m.location_retire_stale({ name: "NGC7000" }))).toBeInTheDocument()
      await waitFor(() => expect(asked()).toBe(2))
      await new Promise((resolve) => setTimeout(resolve, 500))
      expect(asked()).toBe(2)
      // The row was read again after the first review answered.
      expect(order.slice(order.indexOf("library_review_retire_location") + 1)).toContain("library_list_locations")
      expect(retireButton(dialog)).toHaveAttribute("aria-disabled", "true")
      await user.click(retireButton(dialog))
      expect(retires).toEqual([])
    },
    TEST_MS,
  )

  it(
    "reads a fresh review for every availability change, so a second disconnect can retire again (S11a)",
    async () => {
      const setAvailability = (host: ReturnType<typeof settingsHost>, availability: "available" | "offline") => {
        host.state.locations = host.state.locations.map((l) => ({ ...l, location: { ...l.location, availability } }))
      }
      // The row starts offline and the first review says available; the row then catches up. Review 3 answers the second disconnect.
      const { host, asked, retires } = serve([review({ availability: "available" }), review({ availability: "available" }), review({ availability: "offline" })], {
        unique: true,
        onReview: (n, h) => {
          if (n === 0) setAvailability(h, "available")
        },
      })
      const client = createQueryClient()
      const { user, dialog } = await open(client)
      await waitFor(() => expect(asked()).toBe(2))
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      // Disconnect again: the row goes offline while the review on screen still says available.
      setAvailability(host, "offline")
      await act(() => client.invalidateQueries({ queryKey: locationsQuery().queryKey }))
      await waitFor(() => expect(asked()).toBe(3))
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(retireButton(dialog))
      await waitFor(() => expect(retires).toHaveLength(1))
    },
    TEST_MS,
  )

  it(
    "after retiring, offers no reselect and registers and indexes the folder as a new location (S13)",
    async () => {
      const { host, retires } = serve([review()])
      const { user, dialog } = await open()
      await within(dialog).findByText("/Astro/NGC7000")
      await waitFor(() => expect(retireButton(dialog)).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(retireButton(dialog))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      expect(retires).toHaveLength(1)
      // The retired row offers nothing: no Choose folder again, no Rescan.
      const retiredRow = (await screen.findByRole("rowheader", { name: "NGC7000" })).closest("tr") as HTMLElement
      await waitFor(() => expect(within(retiredRow).getByText(m.status_retired())).toBeInTheDocument())
      expect(within(retiredRow).queryByRole("button", { name: new RegExp("NGC7000") })).toBeNull()
      // Add the same folder again as a Captures location and index it.
      host.state.picked = nativePath("/Astro/NGC7000")
      await user.click(screen.getByRole("button", { name: new RegExp(`^${m.storage_add_location()}`) }))
      const add = await screen.findByRole("dialog")
      await user.click(within(add).getByRole("button", { name: m.import_choose_a_folder() }))
      await within(add).findByText("/Astro/NGC7000")
      await user.click(within(add).getByRole("button", { name: m.storage_add_location() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      const registered = host.calls.filter((c) => c.command === "library_register_location")
      expect(registered).toHaveLength(1)
      expect(registered[0]!.args).toMatchObject({ role: "captures", path: nativePath("/Astro/NGC7000") })
      const fresh = host.state.locations.find((l) => l.location.id !== "loc-a")!
      expect(fresh.location.lifecycle).toBe("active")
      const rows = await screen.findAllByRole("rowheader", { name: "NGC7000" })
      expect(rows).toHaveLength(2)
      const freshRow = rows.map((r) => r.closest("tr") as HTMLElement).find((r) => within(r).queryByRole("button", { name: new RegExp("NGC7000") }))!
      await user.click(within(freshRow).getByRole("button", { name: new RegExp("NGC7000") }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.location_index_now()}`) }))
      await waitFor(() => expect(host.calls.filter((c) => c.command === "library_start_scan").map((c) => c.args.locationId)).toEqual([fresh.location.id]))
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
