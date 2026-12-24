/**
 * Calibration › Raw sets (CAL-FR-27; astro_plan-pq6ad): Trash raws is offered
 * for a set whose raws wait for review, names a blocker no confirmation
 * clears, lists the ones the user may confirm, and writes at the revision it
 * read.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { formatNight } from "@/lib/format"
import { m } from "@/lib/i18n"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const ID = "22222222-2222-2222-2222-222222222222"
const doneStep = { state: "done", at: null, reason: null }
const process = (raws: string | null) => ({ id: ID, revision: 4, sessionId: "s", kind: "dark", profileId: null, outputFolder: null, detected: null, stored: null, masterId: "m", raws, steps: { stack: doneStep, detect: doneStep, import: doneStep, register: doneStep, raws: doneStep }, createdAt: "", updatedAt: "" })
const retirement = (blockers: unknown[]) => ({ processId: ID, revision: 4, handed: 20, stackCount: 20, blockers })

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
})

/** The raw set the process reads its camera, filter and night from (CAL-FR-27, astro_plan-8zmy6). */
const rawSetInput = {
  input: { form: "raw_set", sessionId: "s", groupingRevision: 1 },
  kind: "dark",
  form: "raw_set",
  group: { kind: "dark", camera: "ASI294MC", gain: "120", offset: "30", channel: "Ha", dimensions: null, binning: null },
  evidence: { values: { night: { value: "2026-09-18", source: "header" }, filter: { value: "Ha", source: "header" } }, confirmedEquipment: null },
}

function open(calls: Record<string, unknown>[], raws: string | null, blockers: unknown[], report?: unknown) {
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "calibration_list_inputs") return fields.form === "raw_set" ? [rawSetInput] : []
    if (command === "calibration_processes") return [process(raws)]
    if (command === "calibration_raws_retirement") return retirement(blockers)
    if (command === "calibration_trash_raws") {
      calls.push(fields)
      return report ?? { processId: ID, revision: 5, outcome: "trashed", moved: 20, remaining: [] }
    }
    return null
  })
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: ["/calibration"] }) })
  const client = createQueryClient()
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

async function rawSets() {
  await userEvent.click(await screen.findByRole("tab", { name: m.calibration_raw_sets() }))
}

describe("Raw sets", () => {
  it("trashes a set with nothing in the way at the revision it read, with no confirmation flag", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, "pending_review", [])
    await rawSets()
    await userEvent.click(await screen.findByRole("button", { name: m.calibration_trash_raws() }))
    await userEvent.click(await screen.findByRole("button", { name: m.calibration_trash_raws() }))
    await waitFor(() => expect(calls).toEqual([{ processId: ID, revision: 4, confirm: false }]))
  })

  it("lists a blocker the user may confirm and writes with confirm", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, "pending_review", [{ block: "count_differs", field: null, confirmable: true }])
    await rawSets()
    await userEvent.click(await screen.findByRole("button", { name: m.calibration_trash_raws() }))
    expect(await screen.findByText(new RegExp(m.calibration_block_count_differs()))).toBeTruthy()
    await userEvent.click(await screen.findByRole("button", { name: m.calibration_trash_raws() }))
    await waitFor(() => expect(calls).toEqual([{ processId: ID, revision: 4, confirm: true }]))
  })

  it("keeps Trash raws off for a blocker no confirmation clears, and writes nothing", async () => {
    const calls: Record<string, unknown>[] = []
    open(calls, "pending_review", [{ block: "kind_not_in_header", field: null, confirmable: false }])
    await rawSets()
    const button = await screen.findByRole("button", { name: m.calibration_trash_raws() })
    await waitFor(() => expect(button.getAttribute("aria-disabled") === "true" || button.hasAttribute("disabled")).toBe(true))
    await userEvent.click(button)
    expect(calls).toEqual([])
  })

  it("offers nothing once the raws are kept", async () => {
    open([], "kept", [])
    await rawSets()
    await screen.findByText(m.calibration_raws_kept())
    expect(screen.queryByRole("button", { name: m.calibration_trash_raws() })).toBeNull()
  })

  it("tells the sets apart by camera, filter and night", async () => {
    open([], "kept", [])
    await rawSets()
    const row = (await screen.findByText("ASI294MC")).closest("tr")!
    expect(row.textContent).toContain("Ha")
    expect(row.textContent).toContain(formatNight("2026-09-18"))
  })
})
