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
import { guessBands } from "./equipment-unknown-filters"

const TEST_MS = 30_000
const SESSION = "sess-halpha"

/** RedCat with Ha and OIII; its confirmed session `Halpha-test` records FILTER `Halpha`. */
function serve(opts: { hiddenGate?: Promise<void>; failUnknown?: () => boolean } = {}) {
  const base = catalog()
  const rig = base.rigs[0] as Rig
  base.rigs = [{ ...rig, filters: { ...rig.filters, filters: [...rig.filters.filters, { id: "f-oiii", name: "OIII", matchValues: ["OIII"], bands: ["OIII"] }] } }]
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

describe("guessBands", () => {
  it("starts a header value from the bands its name names", () => {
    expect(guessBands("Halpha")).toEqual(["Ha"])
    expect(guessBands("L-eXtreme")).toEqual(["Ha", "OIII"])
    expect(guessBands("S2")).toEqual(["SII"])
    expect(guessBands("Lum")).toEqual(["L"])
    expect(guessBands("Clear")).toEqual([])
  })

  it("matches whole words only, not substrings", () => {
    expect(guessBands("Sharpstar L")).toEqual(["L"])
    expect(guessBands("Alpha")).toEqual([])
    expect(guessBands("Shared")).toEqual([])
    expect(guessBands("Antlia 3nm Ha")).toEqual(["Ha"])
    expect(guessBands("H-alpha 7nm")).toEqual(["Ha"])
    expect(guessBands("Baader O-III")).toEqual(["OIII"])
    expect(guessBands("Red")).toEqual(["R"])
  })

  it("treats digits and underscores as separators, not word characters", () => {
    expect(guessBands("Ha7nm")).toEqual(["Ha"])
    expect(guessBands("Ha_7nm")).toEqual(["Ha"])
    expect(guessBands("Ha3nm")).toEqual(["Ha"])
    expect(guessBands("OIII_3nm")).toEqual(["OIII"])
    expect(guessBands("SII_3nm")).toEqual(["SII"])
  })

  it("keeps near-misses out", () => {
    expect(guessBands("Halpha")).toEqual(["Ha"])
    expect(guessBands("Luminance")).toEqual(["L"])
    expect(guessBands("OIII")).toEqual(["OIII"])
    expect(guessBands("Hb")).toEqual([])
    expect(guessBands("Alpha")).toEqual([])
    expect(guessBands("Lumen")).toEqual([])
    expect(guessBands("Redshift")).toEqual([])
    expect(guessBands("Shared")).toEqual([])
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
    "keeps Save available with no band ticked: it focuses the bands field, says why and saves nothing (FR-046)",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      await user.click(within(await notice()).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.equipment_add_value({ value: "Halpha" }) })
      const bands = within(dialog).getByRole("group", { name: m.equipment_bands() })
      await user.click(within(bands).getByRole("checkbox", { name: "Ha" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      // A group is no tab stop: focus goes to its first checkbox.
      expect(within(bands).getAllByRole("checkbox")[0]).toHaveFocus()
      expect(bands).toBeInvalid()
      expect(bands).toHaveAccessibleDescription(m.equipment_pick_band())
      expect(host.sent("rig_filters_save")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "Add filter fixes the name, preselects Ha and appends Halpha to the rig's list",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      await user.click(within(await notice()).getByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.equipment_add_value({ value: "Halpha" }) })
      const name = within(dialog).getByRole("textbox", { name: m.equipment_name() })
      expect(name).toHaveValue("Halpha")
      expect(name).toHaveAttribute("maxlength", "24")
      const bands = within(dialog).getByRole("group", { name: m.equipment_bands() })
      expect(within(bands).getByRole("checkbox", { name: "Ha" })).toBeChecked()
      expect(within(bands).getByRole("checkbox", { name: "OIII" })).not.toBeChecked()
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("rig_filters_save")).toHaveLength(1))
      expect(host.sent("rig_filters_save")[0]).toEqual({
        equipmentId: "rig-1",
        expectedRevision: 2,
        filters: [
          { id: "f-ha", createId: null, name: "Ha", matchValues: ["Ha"], bands: ["Ha"] },
          { id: "f-oiii", createId: null, name: "OIII", matchValues: ["OIII"], bands: ["OIII"] },
          { id: null, createId: expect.any(String), name: "Halpha", matchValues: ["Halpha"], bands: ["Ha"] },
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
    "while a lost save's outcome is unknown the bands are locked, and Retry after a rig refresh resends it unchanged",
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
      const oiii = within(within(dialog).getByRole("group", { name: m.equipment_bands() })).getByRole("checkbox", { name: "OIII" })
      expect(oiii).toHaveAttribute("aria-disabled", "true")
      await user.click(oiii)
      expect(oiii).not.toBeChecked()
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
