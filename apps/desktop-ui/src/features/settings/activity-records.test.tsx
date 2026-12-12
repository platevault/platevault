// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Activity lists the Activity store's settings edits, refusals and failed
// saves, and searches, pages and exports them (astro_plan-wnaph: J12 S5,
// J13 S6, S10, S11).
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { ActivityOperation } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { createAppRouter } from "@/routes"
import { catalog, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

function row(over: Partial<ActivityOperation> & Pick<ActivityOperation, "id" | "kind">): ActivityOperation {
  return { status: "succeeded", startedAt: "2026-12-11T08:00:00Z", settledAt: "2026-12-11T08:00:00Z", itemOutcomes: [], progress: null, reasons: [], action: null, subject: null, retry: null, change: null, ...over }
}

const feed: ActivityOperation[] = [
  row({ id: "e1", kind: "settings_edit", action: "naming_save", subject: { kind: "setting", id: "naming", label: "Naming" }, change: { before: '"old"', after: '"new"' }, startedAt: "2026-12-11T09:00:00Z" }),
  row({ id: "r1", kind: "refusal", status: "failed", action: "project_close", subject: { kind: "project", id: "p1", label: "NGC 7000" }, reasons: ["The Project has open work"], startedAt: "2026-12-11T08:30:00Z" }),
  row({ id: "f1", kind: "failed_save", status: "failed", action: "lookup_save", subject: { kind: "setting", id: "lookup", label: "Lookup" }, reasons: ["Could not save"], startedAt: "2026-12-11T08:00:00Z" }),
]

function serve(rows: ActivityOperation[]) {
  const host = settingsHost(catalog({ sites: [], defaultSiteId: null, settingsRevision: 3 }))
  mockIPC((command, args) => {
    switch (command) {
      case "activity_list_operations": {
        const { offset, limit } = args as { offset: number; limit: number }
        return rows.slice(offset, offset + limit)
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
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={createQueryClient()} />)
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

describe("Activity audit records", () => {
  it(
    "lists a settings edit as Applied with its values, a refusal as Refused and a failed save as Failed",
    async () => {
      serve(feed)
      renderAt("/activity")
      expect(await screen.findByText("naming_save · Naming")).toBeInTheDocument()
      expect(screen.getByText('"old" → "new"')).toBeInTheDocument()
      expect(screen.getByText("Applied")).toBeInTheDocument()
      expect(screen.getByText("project_close · NGC 7000")).toBeInTheDocument()
      expect(screen.getByText("Refused")).toBeInTheDocument()
      expect(screen.getByText("The Project has open work")).toBeInTheDocument()
      expect(screen.getByText("lookup_save · Lookup")).toBeInTheDocument()
      expect(screen.getByText("Could not save")).toBeInTheDocument()
      expect(screen.queryByText("Refusals isn't available yet.")).toBeNull()
    },
    TEST_MS,
  )

  it(
    "narrows the list to the search text",
    async () => {
      serve(feed)
      const user = renderAt("/activity")
      await screen.findByText("naming_save · Naming")
      await user.type(screen.getByRole("searchbox", { name: "Search activity" }), "ngc")
      await waitFor(() => expect(screen.queryByText("naming_save · Naming")).toBeNull())
      expect(screen.getByText("project_close · NGC 7000")).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "exports the listed rows as CSV",
    async () => {
      const host = serve(feed)
      const user = renderAt("/activity")
      await screen.findByText("naming_save · Naming")
      await user.click(screen.getByRole("button", { name: "Export" }))
      await waitFor(() => expect(host.calls.some((c) => c.command === "activity_export")).toBe(true))
      const call = host.calls.find((c) => c.command === "activity_export")
      expect(call?.args.fileName).toBe("activity.csv")
      expect(call?.args.csv).toContain('"naming_save · Naming","Applied","""old"" → ""new""","2026-12-11T09:00:00Z"')
    },
    TEST_MS,
  )

  it(
    "pages past 50 entries",
    async () => {
      const many = Array.from({ length: 60 }, (_, i) => row({ id: `e${i}`, kind: "settings_edit", action: `save_${String(i).padStart(2, "0")}`, subject: { kind: "setting", id: "s", label: "S" }, change: { before: "1", after: "2" }, startedAt: `2026-12-11T10:${String(59 - i).padStart(2, "0")}:00Z` }))
      serve(many)
      const user = renderAt("/activity")
      await screen.findByText("save_00 · S")
      expect(screen.queryByText("save_59 · S")).toBeNull()
      await user.click(screen.getByRole("button", { name: "Next" }))
      expect(await screen.findByText("save_59 · S")).toBeInTheDocument()
      expect(screen.queryByText("save_00 · S")).toBeNull()
    },
    TEST_MS,
  )
})
