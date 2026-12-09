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
function serve(over: Parameters<typeof catalog>[0], opts: { statusFails?: number } = {}) {
  const host = settingsHost(catalog(over))
  let fails = opts.statusFails ?? 0
  let next = 100
  mockIPC((command, args) => {
    const a = (args ?? {}) as Record<string, unknown>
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
  const settle = (state: ScanOperation["state"], incompleteScopes: NativePathWire[] = []) => {
    const [newest, ...rest] = host.state.scans
    host.state.scans = [{ ...newest!, state, incompleteScopes, finishedAt: "2026-10-29T21:00:00Z" }, ...rest]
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
      expect(await screen.findByText(m.location_unreadable_folders())).toBeTruthy()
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
    "never offers the location's root as a folder: Rescan scans it",
    async () => {
      const captures = location("loc-cap", "Astro-T7 captures", "captures")
      serve({ locations: [captures], scans: [partial("scan-1", "loc-cap", [nativePath("")])] })
      await open()
      const row = await rowOf("Astro-T7 captures")
      expect(within(row).queryByRole("button", { name: m.table_row_details({ name: "Astro-T7 captures" }) })).toBeNull()
      expect(screen.queryByText(m.location_unreadable_folders())).toBeNull()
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
