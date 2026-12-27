// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Activity lists the Activity store's settings edits, refusals and failed
// saves, and searches, pages and exports them (astro_plan-wnaph: J12 S5,
// J13 S6, S10, S11).
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { ActivityOperation } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, location, refusal, scan, settingsHost } from "./__fixtures__/settings-host"
import { activityFeedQuery } from "./queries"

const TEST_MS = 30_000

function row(over: Partial<ActivityOperation> & Pick<ActivityOperation, "id" | "kind">): ActivityOperation {
  return { status: "succeeded", startedAt: "2026-12-11T08:00:00Z", settledAt: "2026-12-11T08:00:00Z", itemOutcomes: [], progress: null, reasons: [], action: null, subject: null, retry: null, lineage: null, change: null, actor: "user", ...over }
}

const feed: ActivityOperation[] = [
  row({ id: "e1", kind: "settings_edit", action: "naming_save", subject: { kind: "settings", id: "7a3c51e0-0064-5000-8000-000000000011", label: "Naming" }, change: { before: '"old"', after: '"new"' }, startedAt: "2026-12-11T09:00:00Z" }),
  row({ id: "r1", kind: "refusal", status: "failed", action: "project_close", subject: { kind: "project", id: "p1", label: "NGC 7000" }, reasons: ["conflict"], startedAt: "2026-12-11T08:30:00Z" }),
  row({ id: "f1", kind: "failed_save", status: "failed", action: "lookup_provider_save", subject: { kind: "setting", id: "lookup", label: "Lookup" }, reasons: ["persistence_failure"], startedAt: "2026-12-11T08:00:00Z" }),
]

interface Serve {
  /** Answer the `call`th `activity_list_operations` (from 0) only once this settles; a rejection is the library's failure. */
  feed?: (call: number) => Promise<void>
}

function serve(rows: ActivityOperation[], { feed }: Serve = {}) {
  const host = settingsHost(catalog({ sites: [], defaultSiteId: null, settingsRevision: 3, locations: [location("loc-1", "Archive", "captures")], scans: [scan("s1", "loc-1")] }))
  let reads = 0
  mockIPC(async (command, args) => {
    switch (command) {
      case "activity_list_operations": {
        host.calls.push({ command, args: args as Record<string, unknown> })
        if (feed) await feed(reads++)
        const { offset, limit, projectId } = args as { offset: number; limit: number; projectId?: string | null }
        // The library filters by Project before it takes the page.
        const scoped = projectId ? rows.filter((r) => r.subject?.kind === "project" && r.subject.id === projectId) : rows
        return scoped.slice(offset, offset + limit)
      }
      case "activity_export":
        host.calls.push({ command, args: args as Record<string, unknown> })
        return true
      default:
        return host.handler(command, args)
    }
  })
  return host
}

function renderAt(url: string) {
  const client = createQueryClient()
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={client} />)
  return Object.assign(userEvent.setup(), { client })
}

// The feed has listed once this row shows; its subject reads the same whatever its action is labelled.
const listed = () => screen.findByText(/· Naming$/)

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

describe("Activity audit records", () => {
  it(
    "lists a settings edit as Applied with its values, a refusal as Refused and a failed save as Failed",
    async () => {
      serve(feed)
      renderAt("/activity")
      await listed()
      expect(screen.getByText("Settings · 7a3c51e0-0064-5000-8000-000000000011")).toBeInTheDocument()
      expect(screen.getByText("Project · p1")).toBeInTheDocument()
      expect(screen.getAllByText("User")).toHaveLength(3)
      expect(screen.getByText("The record changed elsewhere. Review the current version.")).toBeInTheDocument()
      expect(screen.queryByText("conflict")).toBeNull()
      expect(screen.getByText(/^PlateVault couldn't save/)).toBeInTheDocument()
      expect(screen.getByText("Naming saved · Naming")).toBeInTheDocument()
      expect(screen.getByText('"old" → "new"')).toBeInTheDocument()
      expect(screen.getByText("Applied")).toBeInTheDocument()
      expect(screen.getByText("Close project · NGC 7000")).toBeInTheDocument()
      expect(screen.getByText("Refused")).toBeInTheDocument()
      expect(screen.getByText("Online lookup saved · Lookup")).toBeInTheDocument()
      expect(screen.queryByText("Refusals isn't available yet.")).toBeNull()
    },
    TEST_MS,
  )

  it.each([
    ["library_location_save", "Locations changed", "Library locations"],
    ["archive_default_set", "Default archive changed", "Archive"],
    ["library_equipment_save", "Equipment changed", "Equipment"],
    ["planning_site_save", "Observing sites changed", "Sites"],
    ["planning_criteria_save", "Plan criteria changed", "Criteria"],
    ["prepare_profile_save", "Application profiles changed", "Profiles"],
    ["goal_template_save", "Goal templates changed", "Goals"],
    ["workflow_settings_save", "Workflow settings changed", "Workflow"],
    ["planning_save_reminder_lead_time", "Reminder lead time changed", "Reminders"],
  ])(
    "labels the %s edit as %s without repeating its subject",
    async (action, label, subject) => {
      serve([row({ id: "x1", kind: "settings_edit", action, subject: { kind: "setting", id: "s", label: subject }, change: { before: "1", after: "2" } })])
      renderAt("/activity")
      expect(await screen.findByText(label)).toBeInTheDocument()
      expect(screen.queryByText(`${label} · ${subject}`)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "summarises a regroup whose moves are named by ids as counts, not ids",
    async () => {
      const ids = ["7a3c51e0-0064-5000-8000-000000000011", "7a3c51e0-0064-5000-8000-000000000012", "7a3c51e0-0064-5000-8000-000000000013", "7a3c51e0-0064-5000-8000-000000000014"]
      const lineage = { predecessors: [ids[0]!], successors: [ids[1]!, ids[2]!], movedAssets: [ids[3]!, "b"], moves: [{ from: ids[0]!, to: ids[1]!, assets: [ids[3]!, "b"] }] }
      serve([row({ id: "g1", kind: "regroup", lineage })])
      renderAt("/activity")
      const regrouped = (await screen.findByText(m.activity_regroup())).closest("tr") as HTMLElement
      expect(within(regrouped).getByText(m.activity_regroup_detail({ count: 2, moved: "2", from: "1", to: "2" }))).toBeInTheDocument()
      expect(regrouped.textContent).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-/)
    },
    TEST_MS,
  )

  it(
    "lists a created Project, a confirmed Target and a confirmed rig as Applied, named by their action",
    async () => {
      const created = [
        row({ id: "c1", kind: "created", action: "project_create", subject: { kind: "project", id: "p9", label: "Crab LRGB" }, startedAt: "2026-12-11T10:00:00Z" }),
        row({ id: "c2", kind: "created", action: "target_confirm", subject: { kind: "target", id: "t1", label: "M 1" }, startedAt: "2026-12-11T10:01:00Z" }),
        row({ id: "c3", kind: "created", action: "rig_confirm", subject: { kind: "equipment", id: "q1", label: "RedCat 51" }, startedAt: "2026-12-11T10:02:00Z" }),
      ]
      serve([...created, ...feed])
      renderAt("/activity")
      await listed()
      expect(screen.getByText("Project created · Crab LRGB")).toBeInTheDocument()
      expect(screen.getByText("Target confirmed · M 1")).toBeInTheDocument()
      expect(screen.getByText("Rig confirmed · RedCat 51")).toBeInTheDocument()
      expect(screen.getAllByText("Applied")).toHaveLength(4)
    },
    TEST_MS,
  )

  it(
    "lists only one Project's rows with ?project= and clears the scope",
    async () => {
      serve(feed)
      const user = renderAt("/activity?project=p1")
      await screen.findByText(/· NGC 7000$/)
      expect(screen.queryByText(/· Naming$/)).toBeNull()
      expect(screen.queryByText(/· Lookup$/)).toBeNull()
      await user.click(screen.getByRole("button", { name: "Clear Project" }))
      await listed()
      expect(screen.queryByRole("button", { name: "Clear Project" })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "finds a Project's row behind a full page of unrelated newer rows",
    async () => {
      const newer = Array.from({ length: 200 }, (_, i) => row({ id: `n${i}`, kind: "settings_edit", action: "naming_save", subject: { kind: "settings", id: `s${i}`, label: "Naming" }, startedAt: `2026-12-12T08:${String(i % 60).padStart(2, "0")}:00Z` }))
      serve([...newer, ...feed])
      renderAt("/activity?project=p1")
      await screen.findByText(/· NGC 7000$/)
      expect(screen.queryByText(/· Naming$/)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "narrows the list to the search text",
    async () => {
      serve(feed)
      const user = renderAt("/activity")
      await listed()
      await user.type(screen.getByRole("searchbox", { name: "Search activity" }), "ngc")
      await waitFor(() => expect(screen.queryByText(/· Naming$/)).toBeNull())
      expect(screen.getByText(/· NGC 7000$/)).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "exports the listed rows as CSV with their entity and actor",
    async () => {
      const host = serve(feed)
      const user = renderAt("/activity")
      await listed()
      await user.click(screen.getByRole("button", { name: "Export" }))
      await waitFor(() => expect(host.calls.some((c) => c.command === "activity_export")).toBe(true))
      const call = host.calls.find((c) => c.command === "activity_export")
      expect(call?.args.fileName).toBe("activity.csv")
      expect(call?.args.csv).toContain('"Naming saved · Naming","Applied","""old"" → ""new""","Settings · 7a3c51e0-0064-5000-8000-000000000011","User","2026-12-11T09:00:00Z"')
      expect(call?.args.csv).toContain('"Close project · NGC 7000","Refused","The record changed elsewhere. Review the current version.","Project · p1","User"')
    },
    TEST_MS,
  )

  it(
    "pages past 50 entries",
    async () => {
      const many = Array.from({ length: 60 }, (_, i) => row({ id: `e${i}`, kind: "settings_edit", action: `save_${String(i).padStart(2, "0")}`, subject: { kind: "setting", id: "s", label: "S" }, change: { before: "1", after: "2" }, startedAt: `2026-12-11T10:${String(59 - i).padStart(2, "0")}:00Z` }))
      serve(many)
      const user = renderAt("/activity")
      await screen.findByText("save 00 · S")
      expect(screen.queryByText("save 59 · S")).toBeNull()
      await user.click(screen.getByRole("button", { name: "Next" }))
      expect(await screen.findByText("save 59 · S")).toBeInTheDocument()
      expect(screen.queryByText("save 00 · S")).toBeNull()
    },
    TEST_MS,
  )

  it(
    "reads the feed's newest 200 rows once and names the cut when the feed came back full (ruled paged read)",
    async () => {
      const many = Array.from({ length: 450 }, (_, i) => row({ id: `e${i}`, kind: "settings_edit", action: "naming_save", subject: { kind: "settings", id: null, label: `S${i}` }, change: { before: "1", after: "2" }, startedAt: new Date(Date.UTC(2026, 11, 11, 12) - i * 60_000).toISOString() }))
      many[420] = row({ id: "deep", kind: "refusal", status: "failed", action: "project_close", subject: { kind: "project", id: "p-deep", label: "Deep sky" }, reasons: ["conflict"], startedAt: many[420]!.startedAt })
      const host = serve(many)
      const user = renderAt("/activity")
      await screen.findByText(/· S0$/)
      expect(screen.getByText("Newest 200 of each kind")).toBeInTheDocument()
      await user.type(screen.getByRole("searchbox", { name: "Search activity" }), "deep sky")
      await waitFor(() => expect(screen.queryByText(/· S0$/)).toBeNull())
      expect(screen.queryByText(/· Deep sky$/)).toBeNull()
      const offsets = host.calls.filter((c) => c.command === "activity_list_operations").map((c) => c.args.offset)
      expect(offsets).toEqual([0])
    },
    TEST_MS,
  )

  it(
    "narrows to the dates picked, and shows the empty state when none match (J13 S10)",
    async () => {
      const dated = [
        row({ id: "d1", kind: "settings_edit", action: "naming_save", subject: { kind: "settings", id: null, label: "December" }, change: { before: "1", after: "2" }, startedAt: "2026-12-10T12:00:00" }),
        row({ id: "d2", kind: "settings_edit", action: "naming_save", subject: { kind: "settings", id: null, label: "November" }, change: { before: "1", after: "2" }, startedAt: "2026-11-10T12:00:00" }),
      ]
      serve(dated)
      const user = renderAt("/activity")
      await screen.findByText(/· November$/)
      await user.type(screen.getByLabelText("From"), "01/12/2026")
      await waitFor(() => expect(screen.queryByText("Naming saved · November")).toBeNull())
      expect(screen.getByText("Naming saved · December")).toBeInTheDocument()
      await user.type(screen.getByLabelText("To"), "05/12/2026")
      await waitFor(() => expect(screen.queryByText("Naming saved · December")).toBeNull())
      expect(screen.getByText("No operations")).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "keeps Export unavailable while the feed is still reading, with one scan listed (finding 2)",
    async () => {
      let answer = () => {}
      const gate = new Promise<void>((resolve) => (answer = resolve))
      const host = serve(feed, { feed: () => gate })
      const user = renderAt("/activity")
      expect(await screen.findByText("Scanning Archive")).toBeInTheDocument()
      const exporting = screen.getByRole("button", { name: "Export" })
      expect(exporting).toHaveAttribute("aria-disabled", "true")
      await user.click(exporting)
      expect(host.calls.some((c) => c.command === "activity_export")).toBe(false)
      answer()
      await listed()
      await waitFor(() => expect(screen.getByRole("button", { name: "Export" })).not.toHaveAttribute("aria-disabled", "true"))
    },
    TEST_MS,
  )

  it(
    "keeps Export unavailable when the feed read fails beside a scan that read (finding 2)",
    async () => {
      const host = serve(feed, { feed: () => Promise.reject(refusal("persistence_failure")) })
      const user = renderAt("/activity")
      expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
      expect(host.calls.some((c) => c.command === "activity_list_operations")).toBe(true)
      const exporting = screen.getByRole("button", { name: "Export" })
      expect(exporting).toHaveAttribute("aria-disabled", "true")
      await user.click(exporting)
      expect(host.calls.some((c) => c.command === "activity_export")).toBe(false)
    },
    TEST_MS,
  )

  it(
    "keeps Export unavailable while a second feed read is in flight, and after it fails (r2 finding 1)",
    async () => {
      let fail = (_: unknown) => {}
      const second = new Promise<void>((_, reject) => (fail = reject))
      const host = serve(feed, { feed: (call) => (call === 0 ? Promise.resolve() : second) })
      const user = renderAt("/activity")
      await listed()
      await waitFor(() => expect(screen.getByRole("button", { name: "Export" })).not.toHaveAttribute("aria-disabled", "true"))
      void user.client.invalidateQueries({ queryKey: activityFeedQuery().queryKey })
      await waitFor(() => expect(host.calls.filter((c) => c.command === "activity_list_operations")).toHaveLength(2))
      expect(screen.getByText(/· Naming$/)).toBeInTheDocument()
      const exporting = screen.getByRole("button", { name: "Export" })
      expect(exporting).toHaveAttribute("aria-disabled", "true")
      await user.click(exporting)
      fail(refusal("persistence_failure"))
      expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
      expect(screen.getByRole("button", { name: "Export" })).toHaveAttribute("aria-disabled", "true")
      await user.click(screen.getByRole("button", { name: "Export" }))
      expect(host.calls.some((c) => c.command === "activity_export")).toBe(false)
    },
    TEST_MS,
  )
})
