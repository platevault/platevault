/**
 * First-run setup roles (J19 S4; LIB-AC-01): Captures is required and shows
 * its unset prompt while empty; Calibration is optional, so an
 * empty table reads Not set with no warning badge.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, location, scan, settingsHost } from "./__fixtures__/settings-host"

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

async function openSetup(locations: ReturnType<typeof location>[], scans: ReturnType<typeof scan>[] = []) {
  const host = settingsHost(catalog({ locations, setup: "not_started", scans }))
  mockIPC(host.handler)
  const history = createMemoryHistory({ initialEntries: ["/setup"] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
}

describe("First-run setup roles", () => {
  it("J19 S4: an empty optional role reads Not set, not a failed setup", async () => {
    await openSetup([location("loc-cap", "Astro-T7 captures", "captures")])
    const section = await waitForSection("setup-calibration")
    const scoped = within(section)
    expect(scoped.getByText(m.site_optional())).toBeTruthy()
    expect(await scoped.findByText(m.status_not_set())).toBeTruthy()
    expect(scoped.queryByText(m.setup_captures_needed())).toBeNull()
  })

  it("J19 S4: the required Captures role keeps its unset prompt while empty", async () => {
    await openSetup([location("loc-cal", "Astro-T7 calibration", "calibration")])
    const captures = await waitForSection("setup-captures")
    expect(await within(captures).findByText(m.setup_captures_needed())).toBeTruthy()
    expect(within(captures).getByText(m.setup_required())).toBeTruthy()
  })

  it("shows the shared progress indicator, indeterminate, while a scan runs", async () => {
    await openSetup([location("loc-cap", "Astro-T7 captures", "captures")], [scan("scan-1", "loc-cap", "running")])
    const section = await waitForSection("setup-scan")
    const bar = await within(section).findByRole("progressbar")
    expect(bar.getAttribute("aria-valuenow")).toBeNull()
    expect(within(section).getByText(m.setup_footer_running())).toBeTruthy()
  })

  it("names each region once: the step region takes the page title, not the Scan section's", async () => {
    await openSetup([])
    await waitForSection("setup-scan")
    const names = screen.getAllByRole("region").map((r) => r.getAttribute("aria-label") ?? r.getAttribute("aria-labelledby") ?? "")
    expect(screen.getByRole("region", { name: m.setup_welcome_title() })).toBeTruthy()
    expect(screen.getAllByRole("region", { name: m.setup_scan_title() })).toHaveLength(1)
    expect(new Set(names).size).toBe(names.length)
  })
})

async function waitForSection(id: string): Promise<HTMLElement> {
  return waitFor(() => {
    const section = document.getElementById(`${id}-title`)?.closest("section")
    if (!section) throw new Error(`no ${id}`)
    return section
  })
}

describe("Setup page refresh", () => {
  it("F-43: a location registered outside the page appears without a reload", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
    try {
      const host = settingsHost(catalog({ locations: [location("loc-cap", "Astro-T7 captures", "captures")], setup: "not_started", scans: [] }))
      mockIPC(host.handler)
      render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/setup"] }))} client={createQueryClient()} />)
      expect(await screen.findByText("Astro-T7 captures")).toBeTruthy()
      await host.handler("library_register_location", { path: { encoding: "utf8", components: ["x", "elsewhere"] }, displayName: "Registered elsewhere", role: "calibration" })
      await act(async () => {
        await vi.advanceTimersByTimeAsync(3100)
      })
      expect(await screen.findByText("Registered elsewhere")).toBeTruthy()
    } finally {
      vi.useRealTimers()
    }
  })
})
