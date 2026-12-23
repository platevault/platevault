/**
 * The Targets list over a mocked library host: what the user sees without
 * criteria or a planning site, the library's own values in the rows (the
 * graded band strip, the altitude sparkline, the darkness window and the
 * Moon), Suitable filters' clear-time order, and what a search result's
 * click sends when it opens, adds or fails.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { cleanup, render } from "@testing-library/react"
import { afterAll, afterEach, beforeAll } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { candidate, EFFECTIVE, NIGHT, SITE } from "./targets-host"
import { TargetPage } from "../target"
import { TargetsPage } from "../targets"

export const TEST_MS = 30_000

export const M31 = candidate("t-m31", "M 31", { commonName: "Andromeda Galaxy" })

export function planWindow(targetId: string, night: string, startUtc: string, endUtc: string) {
  return { key: `${targetId}-${startUtc}`, startUtc, endUtc, startLocal: startUtc, endLocal: endUtc, timeZone: "Europe/Amsterdam", durationMinutes: 290, night, siteName: "Backyard", peakAltitudeDeg: 71.4 }
}
export function snapshot(targetId: string, designation: string, windows: ReturnType<typeof planWindow>[]) {
  return { targetId, targetRevision: 1, designation, site: SITE, timeZone: "Europe/Amsterdam", firstNight: NIGHT, lastNight: "2026-11-04", criteria: EFFECTIVE, windows, moonLimits: [] }
}
export function planReview(planned: { targetId: string; designation: string }[], snapshots: ReturnType<typeof snapshot>[]) {
  const nights = Array.from({ length: 7 }, (_, i) => ({ night: new Date(Date.parse(`${NIGHT}T00:00:00Z`) + i * 86_400_000).toISOString().slice(0, 10), darkness: null }))
  return { criteria: EFFECTIVE, planned, snapshots, snapshotDigest: "plan-digest", suggestedFileName: "Plan-Backyard-2026-10-29-to-2026-11-04.ics", nights, moonSeparations: [] }
}
export function reminderReview(targetId: string) {
  return {
    targetId,
    designation: targetId,
    site: SITE,
    timeZone: "Europe/Amsterdam",
    settingsRevision: 5,
    criteria: { kind: "moon_curves", criteria: EFFECTIVE },
    leadMinutes: 720,
    permission: { state: "granted" },
    appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
    subscriptionRevision: null,
    upcoming: [],
  }
}
export const M33 = candidate("t-m33", "M 33")
export function blockedSubscription() {
  return {
    targetId: "t-m31",
    siteId: SITE.id,
    siteName: SITE.name,
    siteRevision: SITE.revision,
    settingsRevision: 5,
    criteria: { kind: "moon_curves", criteria: EFFECTIVE },
    leadMinutes: 720,
    state: "blocked",
    blockReason: "permission_denied",
    actions: ["settings", "retry"],
    revision: 4,
    activatedAt: "2026-10-28T10:00:00Z",
    updatedAt: "2026-10-28T10:00:00Z",
  }
}

export function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/targets", component: TargetsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/targets/$targetId", component: TargetPage }),
  ]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
  return { history }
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

