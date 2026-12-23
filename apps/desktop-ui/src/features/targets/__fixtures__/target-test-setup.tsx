/**
 * A Target page over a mocked library host: the library's windows and why
 * a night has none, the Favourite toggle, the reviewed notification opt-in
 * with its real denial, Settings and Retry, a stale revision, and the
 * reviewed calendar export.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, expect } from "vitest"
import type { ObservingWindow_Serialize, ReminderSubscription } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { candidate, EFFECTIVE, NIGHT, row, SITE, targetDetail } from "./targets-host"
import { TargetPage } from "../target"
import { TargetsPage } from "../targets"

export const TEST_MS = 30_000

export const M31 = candidate("t-m31", "M 31")
export const WINDOW: ObservingWindow_Serialize = {
  key: "w-1",
  startUtc: "2026-10-30T19:40:00Z",
  endUtc: "2026-10-31T00:30:00Z",
  startLocal: "2026-10-30T20:40:00+01:00",
  endLocal: "2026-10-31T01:30:00+01:00",
  timeZone: "Europe/Amsterdam",
  durationMinutes: 290,
  night: "2026-10-30",
  siteName: "Backyard",
  peakAltitudeDeg: 71.4,
}
export const WINDOWS = {
  basis: { targetId: "t-m31", targetRevision: 1, designation: "M 31", site: SITE, timeZone: "Europe/Amsterdam", criteria: EFFECTIVE, method: "skymath" },
  nights: [
    { night: NIGHT, windows: [], noWindowReason: "never_dark" },
    { night: "2026-10-30", windows: [WINDOW], noWindowReason: null },
  ],
  unavailableReason: null,
}

export function subscription(over: Partial<ReminderSubscription> = {}): ReminderSubscription {
  return {
    targetId: "t-m31",
    siteId: SITE.id,
    siteName: SITE.name,
    siteRevision: 2,
    settingsRevision: 5,
    criteria: { kind: "moon_curves", criteria: EFFECTIVE },
    leadMinutes: 720,
    state: "enabled",
    blockReason: null,
    actions: [],
    revision: 4,
    activatedAt: "2026-10-28T10:00:00Z",
    updatedAt: "2026-10-28T10:00:00Z",
    ...over,
  }
}

export const status = (subs: ReminderSubscription[]) => ({
  schedulerRunning: true,
  permission: { state: "denied" },
  appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
  subscriptions: subs,
  upcoming: [],
  deliveries: [],
})

export const detail = () => targetDetail(row(M31))

export function renderTarget(path = "/targets/t-m31") {
  const history = createMemoryHistory({ initialEntries: [path] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/targets", component: TargetsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/targets/$targetId", component: TargetPage }),
  ]
  const client = createQueryClient()
  render(<AppRoot router={createShellRouter(history, pages)} client={client} />)
  return { history, client }
}

/** Export calendar… sits in the Target menu: the header takes three standard actions. */
export async function openExport(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: m.target_menu() }))
  const item = await screen.findByRole("menuitem", { name: `${m.plan_export_calendar()}…` })
  await waitFor(() => expect(item).not.toHaveAttribute("aria-disabled", "true"))
  await user.click(item)
}

export const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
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
  cleanup()
  setLocale(DEFAULT_LOCALE)
})

// These cases spell clock times, and the UI shows them in the user's zone, so
// they run in Asia/Dubai (UTC+4, no DST) and expect the UTC instants shifted by
// four hours. A zone other than UTC makes a caller that hard-codes UTC fail.
export const runnerZone = process.env.TZ
beforeAll(() => {
  process.env.TZ = "Asia/Dubai"
})
afterAll(() => {
  if (runnerZone === undefined) delete process.env.TZ
  else process.env.TZ = runnerZone
})

