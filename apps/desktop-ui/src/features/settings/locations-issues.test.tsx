/**
 * Settings › Locations row menu offers the location's own issue (J38 S5b): an
 * offline location's row has `Dismiss issue: …`, a dismissed one `Restore issue: …`,
 * and an unaffected row has neither. The dismissal goes by the library's fingerprint.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { Issue } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, location, settingsHost } from "./__fixtures__/settings-host"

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

const offline = (locationId: string, name: string): Issue => ({
  id: `location-offline:${locationId}`,
  fingerprint: `location-offline|${locationId}|1|`,
  kind: "location-offline",
  severity: "warning",
  count: 1,
  bytes: null,
  name,
  owner: { kind: "location", id: locationId },
  page: { kind: "locations" },
  dismissable: true,
})

function serve(dismissed: boolean) {
  const host = settingsHost(
    catalog({ locations: [location("loc-cold", "Cold-1", "captures", { availability: "offline" }), location("loc-ok", "Astro-T7", "captures")] }),
  )
  const issue = offline("loc-cold", "Cold-1")
  mockIPC((command, args) => {
    if (command === "library_issues") return { issues: dismissed ? [] : [issue], dismissed: dismissed ? [issue] : [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
    return host.handler(command, args)
  })
  return host
}

async function menuOf(name: string) {
  const user = userEvent.setup()
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/settings/locations"] }))} client={createQueryClient()} />)
  const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
  await user.click(within(row).getByRole("button", { name: m.actions_for({ name }) }))
  return user
}

const dismissLabel = m.issue_row_dismiss({ issue: m.issue_location_offline({ name: "Cold-1" }) })
const restoreLabel = m.issue_row_restore({ issue: m.issue_location_offline({ name: "Cold-1" }) })

describe("Settings › Locations row issues", () => {
  it("J38 S5b: an offline location's menu offers Dismiss, which dismisses by fingerprint", async () => {
    const host = serve(false)
    const user = await menuOf("Cold-1")
    await user.click(await screen.findByRole("menuitem", { name: dismissLabel }, SETTLE))
    await waitFor(() => expect(host.calls.filter((c) => c.command === "library_dismiss_issue").map((c) => c.args)).toEqual([{ fingerprint: "location-offline|loc-cold|1|" }]), SETTLE)
  })

  it("a dismissed location issue offers Restore instead of Dismiss", async () => {
    serve(true)
    await menuOf("Cold-1")
    expect(await screen.findByRole("menuitem", { name: restoreLabel }, SETTLE)).toBeTruthy()
    expect(screen.queryByRole("menuitem", { name: dismissLabel })).toBeNull()
  })

  it("a location without an issue offers neither", async () => {
    serve(false)
    await menuOf("Astro-T7")
    await screen.findByRole("menuitem", { name: /^Retire location/ }, SETTLE)
    expect(screen.queryByRole("menuitem", { name: dismissLabel })).toBeNull()
    expect(screen.queryByRole("menuitem", { name: restoreLabel })).toBeNull()
  })
})
