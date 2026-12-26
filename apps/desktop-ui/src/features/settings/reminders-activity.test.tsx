// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Activity, running work and reminders (astro_plan-cge93): J28 S5/S6 archives
// in the status bar and Activity, J29 S14 the confirmation before the default
// site takes the reminders, PLAN-FR-06 the default lead time and reminder state.
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { ACTIVITY_CHANGED_EVENT, type ActivityOperation, type ObservingSite, type ReminderStatus_Serialize, type ScanOperation } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { formatBytes } from "@/lib/format"
import { catalog, scan, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

function site(id: string, name: string): ObservingSite {
  return { id, name, latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: null, obstructionFloorDeg: 0, bortleClass: null, sqmOverride: null, effectiveSqm: 20, sqmSource: "assumed" as const, timeZone: "Europe/Amsterdam", revision: 1, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
}

function operation(over: Partial<ActivityOperation>): ActivityOperation {
  return { id: "op-1", kind: "project_archive", status: "running", startedAt: "2026-12-11T08:00:00Z", settledAt: null, itemOutcomes: [], progress: null, reasons: [], action: null, subject: { kind: "project", id: "p1", label: "NGC 7000" }, retry: null, lineage: null, change: null, actor: null, ...over }
}

const status: ReminderStatus_Serialize = {
  schedulerRunning: true,
  permission: { state: "granted" },
  appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
  subscriptions: [],
  upcoming: [],
  deliveries: [],
}

/** The settings host with the commands this page reads answered from `over`. */
function serve(over: { sites?: ObservingSite[]; defaultSiteId?: string | null; feed?: ActivityOperation[]; reminders?: ReminderStatus_Serialize; lead?: { leadMinutes: number; revision: number }; scans?: ScanOperation[]; retry?: (call: number) => unknown }) {
  const host = settingsHost(catalog({ sites: over.sites ?? [], defaultSiteId: over.defaultSiteId ?? null, settingsRevision: 3, scans: over.scans ?? [] }))
  let broken = false
  const listeners = new Map<number, string>()
  mockIPC((command, args) => {
    switch (command) {
      case "plugin:event|listen": {
        const { handler, event } = args as { handler: number; event: string }
        listeners.set(handler, event)
        return handler
      }
      case "plugin:event|unlisten":
        listeners.delete((args as { eventId: number }).eventId)
        return null
      case "activity_list_operations": {
        host.calls.push({ command, args: args as Record<string, unknown> })
        // The feed is one newest-first page, as the library cuts it.
        const { offset, limit } = args as { offset: number; limit: number }
        return (over.feed ?? []).slice(offset, offset + limit)
      }
      case "activity_running_operations":
        host.calls.push({ command, args: args as Record<string, unknown> })
        if (broken) throw { kind: "persistence_failure", message: "unreadable" }
        return (over.feed ?? []).filter((op) => op.status === "running")
      case "library_retry_scope":
        host.calls.push({ command, args: args as Record<string, unknown> })
        if (over.retry) return over.retry(host.calls.filter((c) => c.command === "library_retry_scope").length)
        return { ...(over.scans ?? [])[0], state: "running" }
      case "planning_reminder_status":
        host.calls.push({ command, args: args as Record<string, unknown> })
        return over.reminders ?? status
      case "planning_reminder_lead_time":
        return over.lead ?? { leadMinutes: 720, revision: 4 }
      case "planning_save_reminder_lead_time": {
        host.calls.push({ command, args: args as Record<string, unknown> })
        const { leadMinutes } = args as { leadMinutes: number }
        return { leadMinutes, revision: 5 }
      }
      default:
        return host.handler(command, args)
    }
  })
  const internals = (window as unknown as { __TAURI_INTERNALS__: { runCallback: (id: number, data: unknown) => void } }).__TAURI_INTERNALS__
  const emit = (event: string, payload: unknown) => {
    for (const [id, name] of [...listeners]) if (name === event) internals.runCallback(id, { event, id, payload })
  }
  return { ...host, emit, breakRunning: () => void (broken = true) }
}

function renderAt(url: string, history = createMemoryHistory({ initialEntries: [url] })) {
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  return userEvent.setup()
}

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
  localStorage.clear()
  cleanup()
  clearMocks()
})

describe("Activity and running work", () => {
  // A full scan a restart stopped: the interrupted scope is the location root,
  // beside a subtree it had already failed. One Retry of the root covers both;
  // the catalog refuses a second scan while the first runs.
  const root = { encoding: "unix-bytes", payload: [], display: "" } as ScanOperation["incompleteScopes"][number]
  const subtree = { encoding: "unix-bytes", payload: [110, 50], display: "n2" } as ScanOperation["incompleteScopes"][number]
  const stoppedScan = { id: "scan-1", locationId: "loc-1", state: "partial", interruptedScope: root, progress: { discovered: 3, metadataRead: 1, unsupported: 0, unreadable: 0 }, issues: [], completeScopes: [], incompleteScopes: [subtree, root], startedAt: "2026-12-11T08:00:00Z", finishedAt: "2026-12-11T08:01:00Z" } as unknown as ScanOperation
  const BUSY = { code: "invalid_input", identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null }

  it(
    "shows a scan a restart stopped as Interrupted with its message and a Retry that rescans its interrupted root once (FR-039)",
    async () => {
      const host = serve({
        scans: [stoppedScan],
        retry: (call) => {
          if (call > 1) throw BUSY
          return { ...stoppedScan, state: "running" }
        },
      })
      const user = renderAt("/activity")
      const row = (await screen.findByText(m.op_index_title_one({ name: "–" }))).closest("tr") as HTMLElement
      expect(within(row).getByText(m.status_interrupted())).toBeInTheDocument()
      expect(within(row).getByText(m.home_scan_interrupted())).toBeInTheDocument()
      await user.click(within(row).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(host.calls.filter((c) => c.command === "library_retry_scope").map((c) => c.args)).toEqual([{ locationId: "loc-1", scope: root }]))
      await waitFor(() => expect(within(row).getByRole("button", { name: m.verb_retry() })).not.toHaveAttribute("aria-busy"))
      expect(host.calls.filter((c) => c.command === "library_retry_scope")).toHaveLength(1)
      expect(screen.queryByText(m.action_failure_invalid_input())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "shows a refused Retry of the interrupted root instead of hiding it (FR-039)",
    async () => {
      serve({
        scans: [stoppedScan],
        retry: () => {
          throw BUSY
        },
      })
      const user = renderAt("/activity")
      const row = (await screen.findByText(m.op_index_title_one({ name: "–" }))).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: m.verb_retry() }))
      expect(await screen.findByText(m.action_failure_invalid_input())).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows no 'isn't available yet' notice on Activity",
    async () => {
      serve({ feed: [operation({})] })
      renderAt("/activity")
      await screen.findByRole("contentinfo")
      await screen.findAllByText(/./)
      expect(screen.queryByText(/available yet/i)).toBeNull()
      expect(screen.queryByText("Refusals isn't available yet.")).toBeNull()
    },
    TEST_MS,
  )

  it(
    "names a running archive in the status bar and lists archives with their item counts and reminders as sent, not delivered (J28 S5, S6)",
    async () => {
      const interrupted = operation({
        id: "op-2",
        kind: "transfer",
        status: "interrupted",
        settledAt: "2026-12-11T08:05:00Z",
        subject: null,
        itemOutcomes: [
          { item: "a", path: "/a" as never, locationId: "l", outcome: "succeeded", reason: null },
          { item: "b", path: "/b" as never, locationId: "l", outcome: "failed", reason: null },
          { item: "c", path: "/c" as never, locationId: "l", outcome: "skipped", reason: null },
        ],
      })
      const reminders: ReminderStatus_Serialize = {
        ...status,
        deliveries: [
          { windowKey: "w1", targetId: "t", siteId: "s", siteName: "Backyard", windowStartUtc: "2026-12-11T20:00:00Z", windowEndUtc: "2026-12-11T23:00:00Z", night: "2026-12-11", dueAt: "2026-12-11T08:00:00Z", state: "submitted", reason: null, createdAt: "2026-12-11T08:00:00Z", updatedAt: "2026-12-11T08:01:00Z" },
        ],
      }
      const regroup = operation({
        id: "op-3",
        kind: "regroup",
        status: "succeeded",
        settledAt: "2026-12-11T08:00:00Z",
        subject: null,
        lineage: { predecessors: ["s"], successors: ["s1", "s2"], movedAssets: ["a", "b", "c", "d"], moves: [{ from: "s", to: "s1", assets: ["a", "b"] }, { from: "s", to: "s2", assets: ["c", "d"] }] },
      })
      serve({ feed: [operation({}), interrupted, regroup], reminders })
      renderAt("/activity")

      const bar = await screen.findByRole("contentinfo")
      const running = await waitFor(() => {
        const group = bar.querySelector('[data-status-work="archive"]')
        expect(group).not.toBeNull()
        return group as HTMLElement
      })
      expect(within(running).getByText(m.op_archive_title({ name: "NGC 7000" }))).toBeInTheDocument()
      expect(within(running).queryByRole("button", { name: new RegExp(m.verb_cancel()) })).toBeNull()

      const transfer = (await screen.findByText(m.activity_transfer())).closest("tr") as HTMLElement
      expect(within(transfer).getByText(m.status_interrupted())).toBeInTheDocument()
      expect(within(transfer).getByText(m.activity_item_counts({ done: "1", failed: "1", skipped: "1" }))).toBeInTheDocument()

      // LIB-AC-37: Activity records where a confirmed regroup moved frames from.
      const regrouped = (await screen.findByText(m.activity_regroup())).closest("tr") as HTMLElement
      expect(within(regrouped).getByText("s → s1 · 2 (a, b); s → s2 · 2 (c, d)")).toBeInTheDocument()

      const reminder = (await screen.findByText(new RegExp(m.activity_reminder()))).closest("tr") as HTMLElement
      expect(within(reminder).getByText(m.activity_reminder_submitted())).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "offers a ⋯ menu on an archive row that opens its project, and none on a row with no subject (J13 S3)",
    async () => {
      const transfer = operation({ id: "op-2", kind: "transfer", status: "succeeded", settledAt: "2026-12-11T08:05:00Z", subject: null })
      serve({ feed: [operation({ status: "succeeded", settledAt: "2026-12-11T08:01:00Z" }), transfer] })
      const history = createMemoryHistory({ initialEntries: ["/activity"] })
      const user = renderAt("/activity", history)

      const bare = (await screen.findByText(m.activity_transfer())).closest("tr") as HTMLElement
      expect(within(bare).queryByRole("button", { name: /more|actions|⋯/i })).toBeNull()
      const row = (await screen.findByText(m.op_archive_title({ name: "NGC 7000" }))).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /more|actions|⋯/i }))
      await user.click(await screen.findByRole("menuitem", { name: m.verb_open() }))
      await waitFor(() => expect(history.location.pathname).toBe("/projects/p1"))
    },
    TEST_MS,
  )

  it(
    "opens the Locations page for that location from a scan row (J13 S3)",
    async () => {
      serve({ feed: [], scans: [scan("s1", "loc-9")] })
      const history = createMemoryHistory({ initialEntries: ["/activity"] })
      const user = renderAt("/activity", history)

      const row = (await screen.findByText(m.op_index_title_one({ name: "–" }))).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /more|actions|⋯/i }))
      await user.click(await screen.findByRole("menuitem", { name: m.verb_open() }))
      await waitFor(() => expect(history.location.pathname).toBe("/settings/locations"))
      expect(new URLSearchParams(history.location.search).get("locationId")).toBe("loc-9")
    },
    TEST_MS,
  )

  it(
    "names a running duplicate scan in the status bar and lists what each settled one found (LIB-AC-43, J38 S9)",
    async () => {
      const scan = (id: string, copies: number, bytes: number) =>
        operation({ id, kind: "duplicate_scan", status: "succeeded", subject: null, settledAt: "2026-12-11T08:01:00Z", duplicates: { copies, bytes } })
      serve({ feed: [operation({ id: "dup-run", kind: "duplicate_scan", subject: null }), scan("dup-none", 0, 0), scan("dup-two", 2, 104_000_000)] })
      renderAt("/activity")

      const bar = await screen.findByRole("contentinfo")
      const running = await waitFor(() => {
        const group = bar.querySelector('[data-status-work="archive"]')
        expect(group).not.toBeNull()
        return group as HTMLElement
      })
      expect(within(running).getByText(m.storage_scan())).toBeInTheDocument()
      expect(await screen.findByText(m.storage_no_duplicates())).toBeInTheDocument()
      expect(screen.getByText(m.issue_duplicates({ count: 2, bytes: formatBytes(104_000_000) }))).toBeInTheDocument()
    },
    TEST_MS,
  )
})

describe("A duplicate scan between polls", () => {
  it(
    "shows a scan that settles between two status polls when its event arrives (J38 S9)",
    async () => {
      const feed: ActivityOperation[] = []
      const host = serve({ feed })
      renderAt("/activity")
      await screen.findByRole("contentinfo")
      await waitFor(() => expect(host.calls.some((call) => call.command === "activity_running_operations")).toBe(true))
      // The scan starts and settles after the last poll and before the next: nothing was running at either.
      feed.unshift(operation({ id: "dup-fast", kind: "duplicate_scan", status: "succeeded", subject: null, settledAt: "2026-12-11T08:01:00Z", duplicates: { copies: 0, bytes: 0 } }))
      host.emit(ACTIVITY_CHANGED_EVENT, "dup-fast")
      expect(await screen.findByText(m.storage_no_duplicates())).toBeInTheDocument()
    },
    TEST_MS,
  )
})

describe("Running work reads", () => {
  it(
    "shows a running archive behind twenty newer records in the status bar",
    async () => {
      const newer = Array.from({ length: 25 }, (_, i) => operation({ id: `done-${i}`, kind: "transfer", status: "succeeded", startedAt: `2026-12-11T09:${String(i).padStart(2, "0")}:00Z`, settledAt: "2026-12-11T10:00:00Z" }))
      serve({ feed: [...newer, operation({ id: "old-run" })] })
      renderAt("/activity")
      const bar = await screen.findByRole("contentinfo")
      await waitFor(() => expect(bar.querySelector('[data-status-work="archive"]')).not.toBeNull(), { timeout: 10_000 })
    },
    TEST_MS,
  )

  it(
    "says the running work is unknown, with its own Retry, once the read fails; the old archive is not left standing",
    async () => {
      const host = serve({ feed: [operation({})] })
      renderAt("/activity")
      const bar = await screen.findByRole("contentinfo")
      await waitFor(() => expect(bar.querySelector('[data-status-work="archive"]')).not.toBeNull())
      host.breakRunning()
      await waitFor(() => expect(bar.querySelector('[data-status-work="failed"]')).not.toBeNull(), { timeout: 15_000 })
      expect(bar.querySelector('[data-status-work="archive"]')).toBeNull()
      expect(within(bar.querySelector('[data-status-work="failed"]') as HTMLElement).getByRole("button", { name: new RegExp(m.verb_retry()) })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "does not poll the full feed or the reminder plans while Activity is open",
    async () => {
      // Fake clock from the start so the status bar's 3 s poll timers are fake too; the poll of running work is the control that the clock moved.
      vi.useFakeTimers({ shouldAdvanceTime: true })
      try {
        const host = serve({ feed: [operation({})] })
        renderAt("/activity")
        await screen.findByText(m.op_archive_title({ name: "NGC 7000" }), undefined, { timeout: 10_000 })
        const count = (command: string) => host.calls.filter((c) => c.command === command).length
        const before = [count("activity_list_operations"), count("planning_reminder_status")]
        const runningBefore = count("activity_running_operations")
        await vi.advanceTimersByTimeAsync(7000)
        expect(count("activity_running_operations")).toBeGreaterThan(runningBefore)
        expect([count("activity_list_operations"), count("planning_reminder_status")]).toEqual(before)
      } finally {
        vi.useRealTimers()
      }
    },
    TEST_MS,
  )
})

describe("Settings › Observing sites › reminders", () => {
  it(
    "confirms the default site before the reminders move, and sends nothing on cancel (J29 S14)",
    async () => {
      const host = serve({ sites: [site("b", "Backyard"), site("r", "Remote site")], defaultSiteId: "b" })
      const user = renderAt("/settings/sites")
      const row = (await screen.findByRole("rowheader", { name: "Remote site" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /Remote site/ }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_make_default()}`) }))
      const confirm = await screen.findByRole("alertdialog")
      expect(within(confirm).getByText(m.site_make_default_title({ name: "Remote site" }))).toBeInTheDocument()
      expect(within(confirm).getByText(m.settings_joined({ first: m.settings_default_named({ name: "Remote site" }), second: m.site_reminders_change({ from: "Backyard", to: "Remote site" }) }))).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: m.verb_cancel() }))
      expect(host.sent("planning_set_default_site")).toEqual([])
      const pill = screen.getByText(m.status_default_site())
      expect(pill.closest("tr")?.querySelector("th")?.textContent).toBe("Backyard")
    },
    TEST_MS,
  )

  it(
    "keeps Save available with a custom lead time cleared: it focuses the amount and saves nothing (FR-046)",
    async () => {
      const host = serve({ sites: [site("b", "Backyard")], defaultSiteId: "b", reminders: status })
      const user = renderAt("/settings/sites")
      expect(await screen.findByText(m.plan_lead_hours({ count: 12 }))).toBeInTheDocument()
      const reminders = screen.getByRole("heading", { name: m.plan_reminders() }).closest("section") as HTMLElement
      await user.click(within(reminders).getByRole("button", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      within(dialog).getByRole("combobox", { name: m.plan_reminder_lead() }).focus()
      await user.keyboard("{ArrowDown}")
      await user.click(await screen.findByRole("option", { name: m.plan_lead_custom() }))
      const amount = within(dialog).getByRole("spinbutton", { name: m.plan_lead_amount() })
      await user.clear(amount)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(amount).toHaveFocus()
      expect(amount).toBeInvalid()
      expect(host.sent("planning_save_reminder_lead_time")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "saves the default lead time from a preset over its own revision, and counts reminders by state",
    async () => {
      const subscription = { targetId: "t", siteId: "b", siteName: "Backyard", siteRevision: 1, settingsRevision: 3, criteria: {} as never, leadMinutes: 720, state: "blocked" as const, blockReason: "permission_denied" as const, actions: [], revision: 1, activatedAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-01T00:00:00Z" }
      const host = serve({ sites: [site("b", "Backyard")], defaultSiteId: "b", reminders: { ...status, permission: { state: "denied" }, subscriptions: [subscription, { ...subscription, targetId: "u", state: "disabled" as const, blockReason: null }] } })
      const user = renderAt("/settings/sites")
      expect(await screen.findByText(m.plan_lead_hours({ count: 12 }))).toBeInTheDocument()
      expect(screen.getByText(m.targets_permission_denied())).toBeInTheDocument()
      const off = screen.getByText("Subscriptions off")
      expect(off.nextElementSibling?.textContent ?? off.parentElement?.textContent).toContain("1")
      for (const label of ["Subscriptions on", "Subscriptions blocked", "Subscriptions to confirm again", "Not sent"]) expect(screen.getByText(label)).toBeInTheDocument()
      expect(screen.queryByText(/asks when you enable|run only while/i)).toBeNull()
      const reminders = screen.getByRole("heading", { name: m.plan_reminders() }).closest("section") as HTMLElement
      await user.click(within(reminders).getByRole("button", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      within(dialog).getByRole("combobox", { name: m.plan_reminder_lead() }).focus()
      await user.keyboard("{ArrowDown}")
      await user.click(await screen.findByRole("option", { name: m.plan_lead_days({ count: 1 }) }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("planning_save_reminder_lead_time")).toEqual([{ leadMinutes: 1440, expectedRevision: 4 }]))
    },
    TEST_MS,
  )
})
