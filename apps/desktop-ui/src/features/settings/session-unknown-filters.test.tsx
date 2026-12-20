/**
 * The session page's unknown FILTER prompt (PLAN-EQ-FR-04, D-W132): a value on
 * this session that its rig does not match offers "Add {value} to {rig}", and
 * the existing filter record that matches it. Against a mocked library host.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { SessionUnknownFilters } from "./session-unknown-filters"

const SESSION = "11111111-1111-1111-1111-111111111111"
const RIG = "22222222-2222-2222-2222-222222222222"

const rig = { equipment: { id: RIG, name: "Newt rig", decisionRevision: 1 }, filters: { equipmentId: RIG, revision: 3, filters: [] }, bands: [], fieldOfView: null }

function renderSession(unknownOn: string[], records: { id: string; name: string; matchValues: string[]; bands: string[]; revision: number }[]) {
  mockIPC((command, args) => {
    switch (command) {
      case "rig_filters_get":
        return rig
      case "rig_unknown_filters":
        return [{ equipmentId: RIG, rigName: "Newt rig", values: [{ value: "Ha 7nm", sessionIds: unknownOn }] }]
      case "library_list_filters":
        return records
      // The library keys values trimmed, NFC and lowercase; a repeat of a key is dropped.
      case "library_normalize_filter_values":
        return ((args as { values: string[][] }).values).map((list) => {
          const seen = new Set<string>()
          return list.filter((v) => !seen.has(v.trim().toLowerCase()) && !!seen.add(v.trim().toLowerCase()))
        })
      default:
        return null
    }
  })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <SessionUnknownFilters rigId={RIG} sessionId={SESSION} />
    </QueryClientProvider>,
  )
}

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

describe("Session › unknown FILTER (PLAN-EQ-FR-04)", () => {
  it("offers Add {value} to {rig} for a value on this session", async () => {
    renderSession([SESSION], [])
    expect(await screen.findByText(m.session_unknown_filter({ value: "Ha 7nm" }))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: new RegExp(m.equipment_add_value_to_rig({ value: "Ha 7nm", rig: "Newt rig" })) })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: /^Use / })).toBeNull()
  })

  it("also offers an existing record that matches the value (D-W132)", async () => {
    renderSession([SESSION], [{ id: "f1", name: "Antlia Ha", matchValues: ["ha 7NM"], bands: ["Ha"], revision: 1 }])
    expect(await screen.findByRole("button", { name: m.session_use_filter_record({ name: "Antlia Ha" }) })).toBeInTheDocument()
  })

  it("shows nothing for a value seen only on other sessions", async () => {
    renderSession(["33333333-3333-3333-3333-333333333333"], [])
    await new Promise((r) => setTimeout(r, 100))
    expect(screen.queryByText(m.session_unknown_filter({ value: "Ha 7nm" }))).toBeNull()
  })
})
