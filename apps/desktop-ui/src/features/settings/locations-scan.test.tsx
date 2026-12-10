/**
 * Settings › Locations scan recovery (J19 S7, S12, S13; LIB-FR-06, LIB-FR-07)
 * over the stateful mocked library host: Retry on a denied location starts a
 * scan whose status the page reads (`library_scan_status`) until it settles,
 * and announces; a folder the last scan could not read is scanned again on
 * its own (`library_retry_scope`), by mouse or keyboard; the root is never
 * offered as a folder; a status read that fails says so and offers Retry.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { NativePathWire, ScanOperation } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, location, nativePath, refusal, scan, settingsHost } from "./__fixtures__/settings-host"
import { SCAN_HISTORY_PAGES, SCAN_PAGE, scanHistoryQuery } from "./queries"

const TEST_MS = 30_000
const SETTLE = { timeout: 5_000 }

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

function partial(id: string, locationId: string, scopes: NativePathWire[]): ScanOperation {
  return { ...scan(id, locationId, "partial"), incompleteScopes: scopes }
}

/**
 * The settings host plus the two scan commands. `library_retry_scope` starts a
 * running scan as `library_start_scan` does; `library_scan_status` answers the
 * scan as the host holds it, after `statusFails` refusals. `settle` finishes a
 * scan the way the library would.
 */
function serve(over: Parameters<typeof catalog>[0], opts: { statusFails?: number; fast?: boolean } = {}) {
  const host = settingsHost(catalog(over))
  let fails = opts.statusFails ?? 0
  let next = 100
  mockIPC((command, args) => {
    const a = (args ?? {}) as Record<string, unknown>
    if (command === "library_start_scan" && opts.fast) {
      // The scan finishes before the page's first read of the list.
      host.calls.push({ command, args: a })
      const done = { ...scan(`scan-${next++}`, a.locationId as string, "completed") }
      host.state.scans = [done, ...host.state.scans]
      host.state.locations = host.state.locations.map((l) => (l.location.id === a.locationId ? { ...l, failure: null, location: { ...l.location, availability: "available" } } : l))
      return done
    }
    if (command === "library_retry_scope") {
      host.calls.push({ command, args: a })
      const started = scan(`scan-${next++}`, a.locationId as string, "running")
      host.state.scans = [started, ...host.state.scans]
      return started
    }
    if (command === "library_scan_status") {
      host.calls.push({ command, args: a })
      if (fails > 0) {
        fails -= 1
        throw refusal("not_found")
      }
      const found = host.state.scans.find((s) => s.id === a.operationId)
      if (!found) throw refusal("not_found")
      return found
    }
    return host.handler(command, args)
  })
  const settle = (state: ScanOperation["state"], incompleteScopes: NativePathWire[] = [], completeScopes: NativePathWire[] = []) => {
    const [newest, ...rest] = host.state.scans
    host.state.scans = [{ ...newest!, state, incompleteScopes, completeScopes, finishedAt: "2026-10-29T21:00:00Z" }, ...rest]
    host.state.locations = host.state.locations.map((l) => (l.location.id === newest!.locationId ? { ...l, failure: null, location: { ...l.location, availability: "available" } } : l))
  }
  const sent = (command: string) => host.calls.filter((c) => c.command === command).map((c) => c.args)
  return { host, settle, sent }
}

async function open() {
  const history = createMemoryHistory({ initialEntries: ["/settings/locations"] })
  const user = userEvent.setup()
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  return { user }
}

async function rowOf(name: string) {
  return (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
}

const announced = () => document.querySelector("[data-live-announcer]")?.textContent ?? ""

describe("Settings › Locations scan recovery", () => {
  it(
    "J19 S7: Retry on a denied location starts a scan, reads its status until it settles, and announces the result",
    async () => {
      const denied = location("loc-cal", "Astro-T7 calibration", "calibration", { availability: "unreadable" })
      denied.failure = { reason: "permission denied", availability: "unreadable", recordedAt: "2026-10-29T20:05:00Z" } as never
      const { settle, sent } = serve({ locations: [denied], scans: [scan("scan-1", "loc-cal", "failed")] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 calibration")
      await user.click(within(row).getByRole("button", { name: m.actions_for({ name: "Astro-T7 calibration" }) }))
      await user.click(await screen.findByRole("menuitem", { name: m.verb_retry() }))
      await waitFor(() => expect(sent("library_start_scan")).toEqual([{ locationId: "loc-cal" }]))
      const started = sent("library_start_scan").length
      expect(started).toBe(1)
      await waitFor(() => expect(sent("library_scan_status").length).toBeGreaterThan(0), SETTLE)
      const operationId = sent("library_scan_status")[0]!.operationId as string
      expect(operationId).toMatch(/^scan-/)
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_running({ name: "Astro-T7 calibration", found: "12", read: "10" })), SETTLE)
      settle("completed")
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_completed({ name: "Astro-T7 calibration" })), SETTLE)
      // Settled: the row reads the library again and no longer scans.
      await waitFor(() => expect(within(row).queryByText(m.location_indexing())).toBeNull(), SETTLE)
      const polls = sent("library_scan_status").length
      await new Promise((resolve) => setTimeout(resolve, 1_500))
      expect(sent("library_scan_status").length).toBe(polls)
    },
    TEST_MS,
  )

  it(
    "J19 S12-S13: a folder the last scan could not read is scanned again on its own, from the keyboard, and a partial result is announced",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const { settle, sent } = serve({ locations: [captures], scans: [partial("scan-1", "loc-cap", [nativePath("2026-09-18")])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByText(m.location_unread_folders_since())).toBeTruthy()
      const again = await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-18" }) })
      again.focus()
      await user.keyboard("{Enter}")
      await waitFor(() => expect(sent("library_retry_scope")).toEqual([{ locationId: "loc-cap", scope: nativePath("2026-09-18") }]))
      expect(sent("library_start_scan")).toEqual([])
      // The detail keeps focus while its button gives way to the running scan.
      await waitFor(() => expect(document.activeElement?.closest("[data-location-detail]")).toBeTruthy(), SETTLE)
      await waitFor(() => expect(screen.getByText(m.location_scan_status_running({ name: "Astro-T7 captures", found: "12", read: "10" }))).toBeTruthy(), SETTLE)
      settle("partial", [nativePath("2026-09-18")])
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_partial({ name: "Astro-T7 captures", count: 1, n: "1" })), SETTLE)
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-18" }) }, SETTLE)).toBeTruthy()
    },
    TEST_MS,
  )

  it(
    "J19 S7: a scan that finishes before the first list read is still announced once",
    async () => {
      const denied = location("loc-cal", "Astro-T7 calibration", "calibration", { availability: "unreadable" })
      denied.failure = { reason: "permission denied", availability: "unreadable", recordedAt: "2026-10-29T20:05:00Z" } as never
      const { sent } = serve({ locations: [denied], scans: [scan("scan-1", "loc-cal", "failed")] }, { fast: true })
      const { user } = await open()
      const row = await rowOf("Astro-T7 calibration")
      await user.click(within(row).getByRole("button", { name: m.actions_for({ name: "Astro-T7 calibration" }) }))
      await user.click(await screen.findByRole("menuitem", { name: m.verb_retry() }))
      await waitFor(() => expect(sent("library_start_scan").length).toBe(1))
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_completed({ name: "Astro-T7 calibration" })), SETTLE)
      const announcements: string[] = []
      const observer = new MutationObserver(() => announcements.push(announced()))
      observer.observe(document.querySelector("[data-live-announcer]")!, { childList: true, characterData: true, subtree: true })
      await new Promise((resolve) => setTimeout(resolve, 1_500))
      observer.disconnect()
      expect(announcements).toEqual([])
    },
    TEST_MS,
  )

  it(
    "retrying one unreadable folder leaves the other one actionable, also after reopening Settings",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const a = nativePath("2026-09-18")
      const b = nativePath("2026-09-19")
      const { settle } = serve({ locations: [captures], scans: [partial("scan-1", "loc-cap", [a, b])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      await user.click(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-18" }) }))
      await waitFor(() => expect(screen.getByText(m.location_scan_status_running({ name: "Astro-T7 captures", found: "12", read: "10" }))).toBeTruthy(), SETTLE)
      settle("completed", [], [a])
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_completed({ name: "Astro-T7 captures" })), SETTLE)
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-19" }) }, SETTLE)).toBeTruthy()
      expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "2026-09-18" }) })).toBeNull()
      // Reopening Settings reads the same scans: the second folder is still offered.
      cleanup()
      const again = await open()
      const reopened = await rowOf("Astro-T7 captures")
      await again.user.click(within(reopened).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-19" }) })).toBeTruthy()
      expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "2026-09-18" }) })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "a folder no scan has read stays actionable however many of its siblings are retried, also after reopening",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const b = nativePath("2026-09-19")
      const siblings = Array.from({ length: 20 }, (_, i) => nativePath(`2026-10-${String(i + 1).padStart(2, "0")}`))
      // Newest first: twenty sibling retries, each read its folder, then the scan that could not read B or them.
      const retries = siblings.map((s, i) => ({ ...scan(`scan-r${i}`, "loc-cap", "completed"), completeScopes: [s] })).reverse()
      serve({ locations: [captures], scans: [...retries, partial("scan-1", "loc-cap", [b, ...siblings])] })
      for (let pass = 0; pass < 2; pass++) {
        const { user } = await open()
        const row = await rowOf("Astro-T7 captures")
        await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
        expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-19" }) }, SETTLE)).toBeTruthy()
        expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "2026-10-01" }) })).toBeNull()
        cleanup()
      }
    },
    TEST_MS,
  )

  it(
    "a cancelled or failed scan never clears a folder: only a scan that finishes reading it does, also after reopening",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const b = nativePath("2026-09-19")
      // Newest first: a Rescan cancelled before it reached B (the root left incomplete, nothing complete), a failed
      // scan that names B complete, then the scan that could not read B.
      const canceled = { ...scan("scan-3", "loc-cap", "canceled"), incompleteScopes: [nativePath("")] }
      const failed = { ...scan("scan-2", "loc-cap", "failed"), completeScopes: [b] }
      serve({ locations: [captures], scans: [canceled, failed, partial("scan-1", "loc-cap", [b])] })
      for (let pass = 0; pass < 2; pass++) {
        const { user } = await open()
        const row = await rowOf("Astro-T7 captures")
        await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
        expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-19" }) }, SETTLE)).toBeTruthy()
        cleanup()
      }
    },
    TEST_MS,
  )

  it(
    "reads at most a fixed number of pages of a long history and keeps only the fold of it",
    async () => {
      const total = 100_000
      const record = (i: number): ScanOperation =>
        i === total - 1 ? partial("scan-old", "loc-cap", [nativePath("2026-09-19")]) : { ...scan(`scan-${i}`, "loc-cap", "completed"), completeScopes: [nativePath(`f-${i % 50}`)] }
      let reads = 0
      mockIPC((command, args) => {
        if (command !== "library_list_operations") throw new Error(command)
        reads += 1
        const { offset, limit } = args as { offset: number; limit: number }
        return Array.from({ length: Math.max(0, Math.min(limit, total - offset)) }, (_, k) => record(offset + k))
      })
      const folded = await scanHistoryQuery("loc-cap").queryFn()
      expect(reads).toBeLessThanOrEqual(SCAN_HISTORY_PAGES)
      // The fold, not the records: the newest scan, the unread folders, and whether older pages went unread.
      expect(folded).toEqual({ latest: record(0), unread: [], checked: SCAN_HISTORY_PAGES * SCAN_PAGE, truncated: true })
    },
    TEST_MS,
  )

  it(
    "says older scan results were not checked when the history is longer than the read, and stays quiet when it is not",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const checked = SCAN_HISTORY_PAGES * SCAN_PAGE
      const capped = m.location_scan_history_capped({ n: String(checked) })
      const newer = Array.from({ length: checked }, (_, i) => ({ ...scan(`scan-r${i}`, "loc-cap", "completed"), completeScopes: [nativePath(`2026-10-${i}`)] }))
      const { sent } = serve({ locations: [captures], scans: [...newer, partial("scan-1", "loc-cap", [nativePath("2026-09-19")])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByText(capped, undefined, SETTLE)).toBeTruthy()
      expect(sent("library_list_operations").filter((a) => a.locationId === "loc-cap").length).toBeLessThanOrEqual(SCAN_HISTORY_PAGES)
      cleanup()
      serve({ locations: [captures], scans: [partial("scan-1", "loc-cap", [nativePath("2026-09-19")])] })
      const again = await open()
      const reopened = await rowOf("Astro-T7 captures")
      await again.user.click(within(reopened).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-19" }) }, SETTLE)).toBeTruthy()
      expect(screen.queryByText(capped)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "a whole-location scan replaces the list of unread folders",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const whole = { ...scan("scan-2", "loc-cap", "partial"), completeScopes: [nativePath("")], incompleteScopes: [nativePath("2026-09-20")] }
      serve({ locations: [captures], scans: [whole, partial("scan-1", "loc-cap", [nativePath("2026-09-19")])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "2026-09-20" }) })).toBeTruthy()
      expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "2026-09-19" }) })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "a partial root scan that could not open a folder keeps the failures below it",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const [a, b, night] = [nativePath("A"), nativePath("B"), nativePath("B/night")]
      const newer = { ...scan("scan-2", "loc-cap", "partial"), completeScopes: [nativePath("")], incompleteScopes: [b] }
      serve({ locations: [captures], scans: [newer, partial("scan-1", "loc-cap", [a, night])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "B" }) })).toBeTruthy()
      expect(screen.getByRole("button", { name: m.location_scope_retry({ path: "B/night" }) })).toBeTruthy()
      expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "A" }) })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "a partial scan of one folder that could not open a subfolder keeps the failures below it",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const [a, b, night] = [nativePath("A"), nativePath("B"), nativePath("B/night")]
      const newer = { ...scan("scan-2", "loc-cap", "partial"), completeScopes: [a, b], incompleteScopes: [b] }
      serve({ locations: [captures], scans: [newer, partial("scan-1", "loc-cap", [a, night])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "B" }) })).toBeTruthy()
      expect(screen.getByRole("button", { name: m.location_scope_retry({ path: "B/night" }) })).toBeTruthy()
      expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "A" }) })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "folders are told apart by their native path, not their display text",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const unix = (payload: number[], display: string): NativePathWire => ({ encoding: "unix-bytes", payload, display })
      // On Unix `\` is part of a name, so `A\B` is a sibling of `A`, not inside it.
      const a = unix([65], "A")
      const aSlashB = unix([65, 92, 66], "A\\B")
      // Two names that are not valid UTF-8 both display as U+FFFD.
      const fe = unix([0xfe], "\uFFFD")
      const ff = unix([0xff], "\uFFFD")
      const done = { ...scan("scan-2", "loc-cap", "completed"), completeScopes: [a, fe] }
      serve({ locations: [captures], scans: [done, partial("scan-1", "loc-cap", [a, aSlashB, fe, ff])] })
      const { user } = await open()
      const row = await rowOf("Astro-T7 captures")
      await user.click(within(row).getByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) }))
      expect(await screen.findByRole("button", { name: m.location_scope_retry({ path: "A\\B" }) })).toBeTruthy()
      expect(screen.getAllByRole("button", { name: m.location_scope_retry({ path: "\uFFFD" }) })).toHaveLength(1)
      expect(screen.queryByRole("button", { name: m.location_scope_retry({ path: "A" }) })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "never offers the location's root as a folder: Rescan scans it",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      serve({ locations: [captures], scans: [partial("scan-1", "loc-cap", [nativePath("")])] })
      await open()
      const row = await rowOf("Astro-T7 captures")
      expect(within(row).queryByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) })).toBeNull()
      expect(screen.queryByText(m.location_unread_folders_since())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "a status read that fails says so and Retry reads it again",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      const { settle, sent } = serve({ locations: [captures], scans: [scan("scan-1", "loc-cap", "running")] }, { statusFails: 1 })
      const { user } = await open()
      expect(await screen.findByText(m.location_scan_status_unread({ name: "Astro-T7 captures" }), undefined, SETTLE)).toBeTruthy()
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_unread({ name: "Astro-T7 captures" })), SETTLE)
      const asked = sent("library_scan_status").length
      settle("failed")
      await user.click(screen.getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(sent("library_scan_status").length).toBeGreaterThan(asked))
      await waitFor(() => expect(announced()).toBe(m.location_scan_status_failed({ name: "Astro-T7 captures" })), SETTLE)
      await waitFor(() => expect(screen.queryByText(m.location_scan_status_unread({ name: "Astro-T7 captures" }))).toBeNull())
    },
    TEST_MS,
  )
})
