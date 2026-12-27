/**
 * Settings › Equipment's unknown FILTER values (J15 S4c/S4d, PLAN-EQ-FR-04,
 * PLAN-EQ-AC-03/04) over the settings host, with `rig_unknown_filters` and
 * the hidden values answered from the host's rigs: Not now and Show, and
 * Add filter from the notice, in both locales.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Rig, RigFilterInput, RigFilterValues, RigHiddenFilter } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, refusal, settingsHost } from "./__fixtures__/settings-host"
import type { BuiltInFilter } from "@/api/ipc"
import { guessPassbands, resolvePassbands } from "@/lib/passbands"

const TEST_MS = 30_000
const SESSION = "sess-halpha"

/** RedCat with Ha and OIII; its confirmed session `Halpha-test` records FILTER `Halpha`. */
function serve(opts: { hiddenGate?: Promise<void>; failUnknown?: () => boolean } = {}) {
  const base = catalog()
  const rig = base.rigs[0] as Rig
  base.rigs = [{ ...rig, filters: { ...rig.filters, filters: [...rig.filters.filters, { id: "f-oiii", name: "OIII", matchValues: ["OIII"], passbands: [{ centreNm: 500.7, fwhmNm: 7 }], bands: ["OIII"] }] } }]
  const host = settingsHost(base)
  let hidden: RigHiddenFilter[] = opts.hiddenGate ? [{ equipmentId: "rig-1", value: "Halpha" }] : []
  const unknown = (): RigFilterValues[] =>
    host.state.rigs
      .filter((r) => !r.filters.filters.some((f) => f.matchValues.includes("Halpha")))
      .map((r) => ({ equipmentId: r.equipment.id, rigName: r.equipment.name, values: [{ value: "Halpha", sessionIds: [SESSION] }] }))
  mockIPC(async (command, args) => {
    const a = (args ?? {}) as { equipmentId?: string; values?: string[]; hidden?: boolean; filters?: RigFilterInput[] }
    if (command === "rig_unknown_filters") {
      if (opts.failUnknown?.()) throw new Error("boom")
      return unknown()
    }
    if (command === "rig_hidden_filters") {
      await opts.hiddenGate
      return hidden
    }
    if (command === "rig_filters_set_hidden") {
      host.calls.push({ command, args: a })
      const values = a.values ?? []
      const was = (value: string) => hidden.some((h) => h.equipmentId === a.equipmentId && h.value === value)
      const changed = values.filter((value) => was(value) !== a.hidden)
      hidden = hidden.filter((h) => !(h.equipmentId === a.equipmentId && changed.includes(h.value)))
      if (a.hidden) hidden = [...hidden, ...changed.map((value) => ({ equipmentId: a.equipmentId ?? "", value }))]
      // The library's answer: an Undo token, none when nothing changed.
      return changed.length > 0 ? { id: "00000000-0000-4000-8000-000000000004", store: "library", entity: `rig-filters/${a.equipmentId}`, afterVersion: 1 } : null
    }
    return host.handler(command, args)
  })
  return host
}

function renderAt(url: string, client = createQueryClient()) {
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={client} />)
  return userEvent.setup()
}

const TITLE = () => m.equipment_unknown_filter({ value: "Halpha", count: 1, n: "1" })
const notice = async () => (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement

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
  localStorage.clear()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

/** The built-in filters as the library seeds them: the aliases the pre-selection reads. */
const BUILT_IN: BuiltInFilter[] = [
  { name: "L", seededAliases: ["l", "lum", "luminance", "clear"], userAliases: [] },
  { name: "R", seededAliases: ["r", "red"], userAliases: [] },
  { name: "Ha", seededAliases: ["ha", "h-alpha", "halpha", "h", "h-a", "hydrogen alpha"], userAliases: [] },
  { name: "SII", seededAliases: ["sii", "s2", "s-ii", "s"], userAliases: [] },
  { name: "OIII", seededAliases: ["oiii", "o3", "o-iii", "o"], userAliases: [] },
]
const lines = (value: string, builtIn = BUILT_IN) => resolvePassbands(guessPassbands(value, builtIn), m).passbands.map((p) => [p.centreNm, p.fwhmNm])

describe("guessPassbands", () => {
  it("starts a header value from the passbands of the filter whose alias it is", () => {
    expect(lines("Halpha")).toEqual([[656.3, 7]])
    expect(lines("L-eXtreme")).toEqual([
      [656.3, 7],
      [500.7, 7],
    ])
    expect(lines("S2")).toEqual([[672.4, 7]])
    expect(lines("Lum")).toEqual([[550, 300]])
    expect(lines("Duo band")).toEqual([
      [656.3, 15],
      [500.7, 35],
    ])
    expect(guessPassbands("L-eXtreme", BUILT_IN).standard).toBe("L_EXTREME")
    expect(guessPassbands("Halpha", BUILT_IN).standard).toBe("custom")
  })

  it("matches the whole alias only, not a substring or a near miss", () => {
    for (const value of ["Sharpstar L", "Alpha", "Shared", "Hb", "Lumen", "Redshift", "Antlia 3nm Ha", "Clear Sky"]) expect(lines(value)).toEqual([])
  })

  it("reads an alias the user added to a built-in filter", () => {
    expect(lines("Lumi 2", [{ name: "L", seededAliases: ["l"], userAliases: ["lumi 2"] }])).toEqual([[550, 300]])
  })

  it("compares trimmed and case-insensitively", () => {
    expect(lines("  HALPHA ")).toEqual([[656.3, 7]])
  })
})

describe("Settings › Equipment unknown filters", () => {
  it(
    "Not now hides the notice under Hidden and Show brings it back, with the filter list unchanged",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const shown = await notice()
      expect(within(shown).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) })).toBeVisible()
      await user.click(within(shown).getByRole("button", { name: m.equipment_not_now() }))
      await waitFor(() => expect(screen.queryByText(TITLE())).toBeNull())
      expect(screen.getByText(m.equipment_hidden())).toBeVisible()
      expect(host.sent("rig_filters_set_hidden")).toEqual([{ equipmentId: "rig-1", values: ["Halpha"], hidden: true }])

      await user.click(screen.getByRole("button", { name: m.equipment_show() }))
      await notice()
      expect(screen.queryByText(m.equipment_hidden())).toBeNull()
      expect(host.sent("rig_filters_set_hidden").at(-1)).toEqual({ equipmentId: "rig-1", values: ["Halpha"], hidden: false })
      expect(host.sent("rig_filters_save")).toEqual([])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "OIII"])
    },
    TEST_MS,
  )

  it(
    "keeps Save available with no passband: it focuses the passbands field, says why and saves nothing (FR-046)",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      await user.click(within(await notice()).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.equipment_add_value({ value: "Halpha" }) })
      const passbands = within(dialog).getByRole("group", { name: m.equipment_passbands() })
      await user.click(within(dialog).getByRole("button", { name: m.equipment_passband_remove({ n: 1 }) }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(passbands).toHaveFocus()
      expect(passbands).toBeInvalid()
      expect(passbands).toHaveAccessibleDescription(m.equipment_passband_error_none())
      expect(host.sent("rig_filters_save")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "Add filter fixes the name, preselects the Ha passband and appends Halpha to the rig's list",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      await user.click(within(await notice()).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.equipment_add_value({ value: "Halpha" }) })
      const name = within(dialog).getByRole("textbox", { name: m.equipment_name() })
      expect(name).toHaveValue("Halpha")
      expect(name).toHaveAttribute("maxlength", "24")
      const row = within(dialog).getByRole("group", { name: m.equipment_passband_row({ n: 1 }) })
      expect(within(row).getByRole("combobox", { name: m.equipment_passband_line() })).toHaveTextContent(m.equipment_passband_line_option({ name: "Ha", centre: "656.3" }))
      expect(within(row).getByRole("combobox", { name: m.equipment_passband_width() })).toHaveTextContent(m.equipment_passband_nm({ value: "7" }))
      expect(within(dialog).queryByRole("group", { name: m.equipment_passband_row({ n: 2 }) })).toBeNull()
      expect(within(dialog).getByRole("status")).toHaveTextContent("Ha 7 nm")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("rig_filters_save")).toHaveLength(1))
      expect(host.sent("rig_filters_save")[0]).toEqual({
        equipmentId: "rig-1",
        expectedRevision: 2,
        filters: [
          { id: "f-ha", createId: null, name: "Ha", matchValues: ["Ha"], passbands: [{ centreNm: 656.3, fwhmNm: 7 }], bands: ["Ha"] },
          { id: "f-oiii", createId: null, name: "OIII", matchValues: ["OIII"], passbands: [{ centreNm: 500.7, fwhmNm: 7 }], bands: ["OIII"] },
          { id: null, createId: expect.any(String), name: "Halpha", matchValues: ["Halpha"], passbands: [{ centreNm: 656.3, fwhmNm: 7 }], bands: [] },
        ],
        edits: [],
        removed: [],
      })
      expect(host.submissionIds("rig_filters_save")).toEqual([expect.any(String)])
      await waitFor(() => expect(screen.queryByText(TITLE())).toBeNull())
    },
    TEST_MS,
  )

  it(
    "a Retry of an Add filter save whose reply was lost sends the same ids and adds Halpha once",
    async () => {
      const host = serve()
      let lost = false
      const answer = host.handler
      host.handler = (command, args) => {
        const result = answer(command, args)
        if (command === "rig_filters_save" && !lost) {
          lost = true
          throw refusal("persistence_failure")
        }
        return result
      }
      const user = renderAt("/settings/equipment")
      await user.click(within(await notice()).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.equipment_add_value({ value: "Halpha" }) })
      const save = () => within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) })
      await user.click(save())
      await waitFor(() => expect(host.sent("rig_filters_save")).toHaveLength(1))
      await user.click(save())
      await waitFor(() => expect(host.sent("rig_filters_save")).toHaveLength(2))
      const [first, second] = host.sent("rig_filters_save")
      expect(second).toEqual(first)
      const [a, b] = host.submissionIds("rig_filters_save")
      expect(a).toEqual(expect.any(String))
      expect(b).toBe(a)
      // The retry answers the recorded save, so it succeeds instead of meeting the list's new revision.
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "OIII", "Halpha"])
    },
    TEST_MS,
  )

  it(
    "while a lost save's outcome is unknown the passbands are locked, and Retry after a rig refresh resends it unchanged",
    async () => {
      const host = serve()
      let lost = false
      const answer = host.handler
      host.handler = (command, args) => {
        const result = answer(command, args)
        if (command === "rig_filters_save" && !lost) {
          lost = true
          throw refusal("persistence_failure")
        }
        return result
      }
      const client = createQueryClient()
      const user = renderAt("/settings/equipment", client)
      await user.click(within(await notice()).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.equipment_add_value({ value: "Halpha" }) })
      const save = () => within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) })
      await user.click(save())
      await waitFor(() => expect(host.sent("rig_filters_save")).toHaveLength(1))
      // The rig list refreshes: it now holds the committed Halpha at a new revision.
      const reads = () => host.calls.filter((c) => c.command === "library_list_rig_filters").length
      const before = reads()
      await act(() => client.invalidateQueries())
      await waitFor(() => expect(reads()).toBeGreaterThan(before))
      const remove = within(dialog).getByRole("button", { name: m.equipment_passband_remove({ n: 1 }) })
      expect(remove).toBeDisabled()
      expect(within(dialog).getByRole("button", { name: m.equipment_passband_add() })).toBeDisabled()
      await user.click(remove)
      expect(within(dialog).getByRole("group", { name: m.equipment_passband_row({ n: 1 }) })).toBeVisible()
      expect(within(dialog).getByRole("button", { name: m.verb_cancel() })).toBeEnabled()
      await user.click(save())
      await waitFor(() => expect(host.sent("rig_filters_save")).toHaveLength(2))
      const [first, second] = host.sent("rig_filters_save")
      expect(second).toEqual(first)
      const [a, b] = host.submissionIds("rig_filters_save")
      expect(b).toBe(a)
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "OIII", "Halpha"])
    },
    TEST_MS,
  )

  it(
    "offers nothing for a value until the hidden read resolves, then only for values that are not hidden",
    async () => {
      let release = () => {}
      serve({ hiddenGate: new Promise<void>((r) => (release = r)) })
      renderAt("/settings/equipment")
      await new Promise((r) => setTimeout(r, 500))
      expect(screen.queryByText(TITLE())).toBeNull()
      expect(screen.queryByRole("button", { name: m.equipment_not_now() })).toBeNull()
      release()
      await screen.findByText(m.equipment_hidden())
      expect(screen.queryByText(TITLE())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "shows the read error with Retry when the unknown-filter read fails, and Retry restores the notice",
    async () => {
      let fail = true
      serve({ failUnknown: () => fail })
      const user = renderAt("/settings/equipment")
      const retry = await screen.findByRole("button", { name: m.verb_retry() })
      expect(screen.queryByText(TITLE())).toBeNull()
      fail = false
      await user.click(retry)
      await notice()
    },
    TEST_MS,
  )
})
