/**
 * Settings and first-run setup over a stateful mocked library host
 * (`__fixtures__/settings-host.ts`): what each section reads and sends, a
 * save that survives a remount, a failed save that keeps the user's edits, a
 * stale revision that is read again, refusals shown beside their control,
 * the native folder picker's Cancel and pick (Add location… and Remap…), a
 * rig's filter list, and the Index step's planning criteria (LIB-FR-31,
 * LIB-AC-47) in both locales.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest"
import { readFileSync } from "node:fs"
import type { GoalTemplate, LocationState, Rig, RigFilter } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale, setSingleKeyShortcuts } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { formatBytes, formatCount, formatList } from "@/lib/format"
import { DEFAULT_LOCALE, LOCALES, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { CRITERIA, WORKFLOW, catalog, location, nativePath, refusal, scan, settingsHost } from "./__fixtures__/settings-host"
import { argsText, parseArgs } from "./applications-page"
import { roleTitle } from "./locations"
import { formatName, formatValues } from "./rig-filter-text"
import { endWalk, openWalk, resetWalkEndedForTests, walkIsOpen, walkStops } from "./walk"

const TEST_MS = 30_000

function serve(...args: Parameters<typeof settingsHost>) {
  const host = settingsHost(...args)
  mockIPC(host.handler)
  return host
}

function renderAt(url: string, client = createQueryClient()) {
  const history = createMemoryHistory({ initialEntries: [url] })
  render(<AppRoot router={createAppRouter(history)} client={client} />)
  return { history, user: userEvent.setup(), client }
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
  act(endWalk)
  localStorage.clear()
  resetWalkEndedForTests()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

const label = (name: string, unit: string) => m.fields_label_unit({ label: name, unit })
/** An action's accessible name: its label, with the "…" a dialog-opening action adds. */
const named = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}…?$`)

async function choose(user: ReturnType<typeof userEvent.setup>, scope: HTMLElement, field: string, option: string) {
  await user.click(within(scope).getByRole("combobox", { name: field }))
  await user.click(await screen.findByRole("option", { name: option }))
}

describe.each(LOCALES)("Settings in %s", (locale) => {
  beforeEach(() => {
    act(() => setLocale(locale))
  })

  it(
    "opens bare /settings on Appearance, with every section in the section list",
    async () => {
      serve()
      const { history } = renderAt("/settings")
      expect(await screen.findByRole("heading", { level: 2, name: m.settings_appearance() })).toBeInTheDocument()
      await waitFor(() => expect(history.location.pathname).toBe("/settings/appearance"))
      const sections = screen.getByRole("navigation", { name: m.settings_sections() })
      for (const name of [m.settings_help(), m.common_locations(), m.settings_equipment(), m.settings_matching(), m.settings_naming(), m.settings_sites(), m.settings_goal_templates(), m.settings_applications(), m.settings_about()]) {
        expect(within(sections).getByRole("link", { name })).toBeInTheDocument()
      }
      // One density: Appearance offers the theme and the language, and no density control at all.
      expect(screen.getByRole("combobox", { name: m.shell_language() })).toBeInTheDocument()
      const main = screen.getByRole("main")
      expect(within(main).queryByText(/densit/i)).toBeNull()
      const controls = [...within(main).queryAllByRole("combobox"), ...within(main).queryAllByRole("radiogroup"), ...within(main).queryAllByRole("slider"), ...within(main).queryAllByRole("switch")]
      expect(controls.map((control) => control.getAttribute("aria-label") ?? control.textContent ?? "").filter((name) => /densit/i.test(name))).toEqual([])
    },
    TEST_MS,
  )

  it(
    "registers a location only from a picked folder: Cancel answers null and registers nothing, a pick sends the NativePath",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/locations")
      await user.click(await screen.findByRole("button", { name: named(m.storage_add_location()) }))
      const dialog = await screen.findByRole("dialog")
      // Cancel in the native picker: nothing is chosen and Register stays unavailable.
      await user.click(within(dialog).getByRole("button", { name: m.import_choose_a_folder() }))
      await waitFor(() => expect(host.sent("library_pick_folder")).toHaveLength(1))
      expect(within(dialog).getByText(m.status_not_set())).toBeInTheDocument()
      const register = within(dialog).getByRole("button", { name: m.storage_add_location() })
      expect(register).toHaveAttribute("aria-disabled", "true")

      host.state.picked = nativePath("/Volumes/Astro/Lights")
      await user.click(within(dialog).getByRole("button", { name: m.import_choose_a_folder() }))
      expect(await within(dialog).findByText("/Volumes/Astro/Lights")).toBeInTheDocument()
      expect(within(dialog).getByRole("textbox", { name: m.location_display_name() })).toHaveValue("Lights")
      await user.click(within(dialog).getByRole("button", { name: m.storage_add_location() }))
      await waitFor(() => expect(host.sent("library_register_location")).toEqual([{ path: nativePath("/Volumes/Astro/Lights"), displayName: "Lights", role: "captures" }]))
      expect(await screen.findByRole("rowheader", { name: "Lights" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows the library's refusal beside a rig it won't delete, and keeps the rig",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      host.fail("library_delete_equipment", "invalid_input", "none")
      await user.click(within(row).getByRole("button", { name: new RegExp("RedCat 51") }))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(m.settings_remove()) }))
      const confirm = await screen.findByRole("alertdialog")
      await user.click(within(confirm).getByRole("button", { name: m.settings_remove() }))
      expect(await screen.findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      expect(host.sent("library_delete_equipment")).toEqual([{ equipmentId: "rig-1", expectedRevision: 4 }])
      expect(screen.getByRole("rowheader", { name: "RedCat 51" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows a library refusal beside a matching field it names",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/matching")
      await user.click(await screen.findByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_label_matching() })
      const centre = within(dialog).getByLabelText(label(m.equipment_matching_centre(), m.settings_unit_arcmin()))
      host.fail("workflow_settings_save", "invalid_input", "retry", "framing.maxCentreOffsetArcmin")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.form_field_refused())).toBeInTheDocument()
      expect(centre).toHaveAttribute("aria-invalid", "true")
    },
    TEST_MS,
  )
  it(
    "marks an invalid Moon limits cell and focuses it, with no added text and no Retry",
    async () => {
      const lib = serve()
      const { user } = renderAt("/settings/matching")
      await user.click(await screen.findByRole("button", { name: named(m.tonight_moon_limits()) }))
      const dialog = await screen.findByRole("dialog", { name: m.tonight_moon_limits() })
      const cell = within(dialog).getAllByRole("spinbutton")[0] as HTMLElement
      await user.clear(cell)
      await user.type(cell, "999")
      const before = dialog.textContent
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(cell).toHaveAttribute("aria-invalid", "true")
      await waitFor(() => expect(cell).toHaveFocus())
      expect(dialog.textContent).toBe(before)
      expect(within(dialog).queryByRole("button", { name: m.verb_retry() })).toBeNull()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).not.toHaveAttribute("aria-disabled", "true")
      expect(lib.sent("workflow_settings_save") ?? []).toEqual([])
    },
    TEST_MS,
  )
  it(
    "requires dark and bias window days to be whole numbers",
    async () => {
      serve()
      const { user } = renderAt("/settings/matching")
      await user.click(await screen.findByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_label_matching() })
      const days = within(dialog).getByLabelText(label(m.equipment_matching_window_days(), m.calibration_unit_days()))
      await user.clear(days)
      expect(await within(dialog).findByText(m.common_enter_number())).toBeInTheDocument()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")

      await user.clear(days)
      await user.type(days, "1.5")
      expect(within(dialog).getByText(m.common_enter_number())).toBeInTheDocument()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")
    },
    TEST_MS,
  )
  it(
    "requires the flat window nights to be a whole number",
    async () => {
      serve()
      const { user } = renderAt("/settings/matching")
      await user.click(await screen.findByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_label_matching() })
      const nights = within(dialog).getByLabelText(label(m.equipment_matching_window_nights(), m.equipment_unit_nights()))
      await user.clear(nights)
      expect(await within(dialog).findByText(m.common_enter_number())).toBeInTheDocument()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")

      await user.type(nights, "1.5")
      expect(within(dialog).getByText(m.common_enter_number())).toBeInTheDocument()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")
    },
    TEST_MS,
  )

  it(
    "keeps a rig's edits through a stale revision and saves them over the revision read again",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: new RegExp("RedCat 51") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      // Someone else saved the rig since the page read it.
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, equipment: { ...rig.equipment, decisionRevision: 7 } }]
      const telescope = within(dialog).getByRole("textbox", { name: m.equipment_telescope() })
      await user.clear(telescope)
      await user.type(telescope, "Esprit 100")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      expect(within(dialog).getByRole("textbox", { name: m.equipment_telescope() })).toHaveValue("Esprit 100")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(host.sent("library_save_equipment").map((args) => args.expectedRevision)).toEqual([4, 7]))
      expect(host.state.rigs[0]?.equipment.telescope).toBe("Esprit 100")
    },
    TEST_MS,
  )

  async function openRigFilters(user: ReturnType<typeof userEvent.setup>) {
    const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp("RedCat 51") }))
    await user.click(await screen.findByRole("menuitem", { name: named(m.equipment_edit_filters()) }))
    return screen.findByRole("dialog", { name: m.equipment_filters_title({ name: "RedCat 51" }) })
  }

  it(
    "saves a rig's filter list over its revision, and the saved list shows after a remount",
    async () => {
      const host = serve()
      const first = renderAt("/settings/equipment")
      const dialog = await openRigFilters(first.user)
      await first.user.click(within(dialog).getByRole("button", { name: m.equipment_add_filter() }))
      const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
      await first.user.type(within(added).getByRole("textbox", { name: m.equipment_name() }), "OIII 3nm")
      expect(within(added).getByRole("textbox", { name: m.equipment_matches_filter() })).toHaveAttribute("placeholder", m.equipment_matches_example())
      await first.user.type(within(added).getByRole("textbox", { name: m.equipment_matches_filter() }), "OIII, O3")
      // Save stays unavailable until the new filter passes a band.
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")
      await first.user.click(within(added).getByRole("checkbox", { name: "OIII" }))
      await first.user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save")).toEqual([
        {
          equipmentId: "rig-1",
          filters: [
            { id: "f-ha", createId: null, name: "Ha", matchValues: ["Ha"], bands: ["Ha"] },
            { id: null, createId: expect.any(String), name: "OIII 3nm", matchValues: ["OIII", "O3"], bands: ["OIII"] },
          ],
          expectedRevision: 2,
          edits: [],
          removed: [],
        },
      ])

      cleanup()
      mockIPC(host.handler)
      renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      expect(await within(row).findByText(formatList(["Ha", "OIII 3nm"]))).toBeInTheDocument()
    },
    TEST_MS,
  )

  /** Add one filter named `name` with FILTER values `values` (none when empty) and the OIII band. */
  async function addFilter(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement, name: string, values: string) {
    await user.click(within(dialog).getByRole("button", { name: m.equipment_add_filter() }))
    const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
    await user.type(within(added).getByRole("textbox", { name: m.equipment_name() }), name)
    if (values) await user.type(within(added).getByRole("textbox", { name: m.equipment_matches_filter() }), values)
    await user.click(within(added).getByRole("checkbox", { name: "OIII" }))
    return added
  }

  const retryOrSave = () => new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`)

  it.each([
    ["with FILTER values", "OIII, O3"],
    ["without FILTER values", ""],
  ])(
    "a Retry of a list save that committed but whose reply failed adds the new filter once (%s)",
    async (_, values) => {
      const host = serve()
      // The first list save commits, then its reply is lost.
      let lost = false
      mockIPC((command, args) => {
        const answer = host.handler(command, args)
        if (command === "rig_filters_save" && !lost) {
          lost = true
          throw refusal("persistence_failure")
        }
        return answer
      })
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      await addFilter(user, dialog, "OIII 3nm", values)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "OIII 3nm"])
      // Retry until the dialog closes: the first Retry meets the list's new revision.
      for (let n = 0; n < 3 && screen.queryByRole("dialog") !== null; n++) {
        await user.click(within(dialog).getByRole("button", { name: retryOrSave() }))
        await waitFor(() => expect(host.sent("rig_filters_save").length).toBe(n + 2))
      }
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const sent = host.sent("rig_filters_save") as { filters: { id: string | null; createId: string | null }[] }[]
      const createId = sent[0]?.filters[1]?.createId
      expect(createId).toEqual(expect.any(String))
      // Every send names the one record the first save created.
      expect(sent.map((args) => args.filters[1]?.id ?? args.filters[1]?.createId)).toEqual(sent.map(() => createId))
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "OIII 3nm"])
      expect(host.state.rigs[0]?.filters.filters[1]?.id).toBe(createId)
    },
    TEST_MS,
  )

  /** The first `rig_filters_save` commits and its reply is lost; `between` runs as another writer before the user's Retry. */
  /** The dialog's rows read as the rig on the host: names, FILTER values and bands, in order. */
  function expectDraftIsRig(dialog: HTMLElement, host: ReturnType<typeof serve>) {
    const checked = (el: HTMLElement) => (el.getAttribute("aria-checked") ?? String((el as HTMLInputElement).checked)) === "true"
    const rows = within(dialog).queryAllByRole("group").filter((group) => within(group).queryByRole("textbox", { name: m.equipment_name() }) !== null)
    const shown = rows.map((row) => [
      (within(row).getByRole("textbox", { name: m.equipment_name() }) as HTMLInputElement).value,
      (within(row).getByRole("textbox", { name: m.equipment_matches_filter() }) as HTMLInputElement).value,
      ["L", "R", "G", "B", "Ha", "SII", "OIII"].filter((band) => checked(within(row).getByRole("checkbox", { name: band }))),
    ])
    expect(shown).toEqual((host.state.rigs[0]?.filters.filters ?? []).map((f) => [formatName(f.name), formatValues(f.matchValues), f.bands]))
  }

  async function lostReplyThen(between: (host: ReturnType<typeof serve>) => void) {
    const host = serve()
    let lost = false
    mockIPC((command, args) => {
      const answer = host.handler(command, args)
      if (command === "rig_filters_save" && !lost) {
        lost = true
        between(host)
        throw refusal("persistence_failure")
      }
      return answer
    })
    const { user } = renderAt("/settings/equipment")
    const dialog = await openRigFilters(user)
    await addFilter(user, dialog, "OIII 3nm", "OIII")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
    return { host, user, dialog }
  }

  it(
    "a Retry after a lost reply keeps a rename another writer saved meanwhile",
    async () => {
      const { host, user, dialog } = await lostReplyThen((host) => {
        const created = host.state.rigs[0]?.filters.filters.find((f) => f.name === "OIII 3nm")
        if (!created) throw new Error("the first save committed")
        host.handler("library_save_filter", { input: { ...created, name: "Saved elsewhere" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
      })
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "Saved elsewhere"])
      const ids = host.submissionIds("rig_filters_save")
      expect(ids).toHaveLength(2)
      expect(ids[1]).toBe(ids[0])
      expect(host.sent("rig_filters_save")[1]).toEqual(host.sent("rig_filters_save")[0])
    },
    TEST_MS,
  )

  it.each([
    ["kept as a record", false],
    ["then deleted", true],
  ])(
    "a Retry after a lost reply does not select again a filter another save deselected (%s)",
    async (_, deleted) => {
      const { host, user, dialog } = await lostReplyThen((host) => {
        const rig = host.state.rigs[0]
        const created = rig?.filters.filters.find((f) => f.name === "OIII 3nm")
        if (!rig || !created) throw new Error("the first save committed")
        const ha = rig.filters.filters.filter((f) => f.id !== created.id).map((f) => ({ ...f, createId: null }))
        host.handler("rig_filters_save", { equipmentId: rig.equipment.id, filters: ha, expectedRevision: rig.filters.revision, edits: [], submissionId: crypto.randomUUID() })
        if (deleted) host.handler("library_delete_filter", { filterId: created.id, expectedRevision: 1 })
      })
      const after = host.state.rigs[0]?.filters
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters).toEqual(after)
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha"])
    },
    TEST_MS,
  )

  it(
    "a Retry after a lost reply keeps only the edits made since, over the saved state",
    async () => {
      const { host, user, dialog } = await lostReplyThen((host) => {
        const created = host.state.rigs[0]?.filters.filters.find((f) => f.name === "OIII 3nm")
        if (!created) throw new Error("the first save committed")
        host.handler("library_save_filter", { input: { ...created, name: "Saved elsewhere" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
      })
      // After the failed reply the user changes the Ha filter's bands.
      const ha = within(dialog).getAllByRole("group")[0] as HTMLElement
      await user.click(within(ha).getByRole("checkbox", { name: "R" }))
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const filters = host.state.rigs[0]?.filters.filters
      expect(filters?.map((f) => [f.name, f.bands])).toEqual([["Ha", ["R", "Ha"]], ["Saved elsewhere", ["OIII"]]])
      const sent = host.sent("rig_filters_save")
      expect(sent).toHaveLength(3)
      expect(host.submissionIds("rig_filters_save")[2]).not.toBe(host.submissionIds("rig_filters_save")[0])
      // The new save edits only the Ha record's bands and selects the renamed record by id.
      expect(sent[2]?.edits).toEqual([expect.objectContaining({ id: "f-ha", name: null, matchValues: null, bands: ["R", "Ha"] })])
    },
    TEST_MS,
  )

  /** The first save by `command` commits and its reply is lost; `between` runs as another writer before the user's Retry. */
  function loseFirstReply(command: string, between: (host: ReturnType<typeof serve>) => void) {
    const host = serve()
    let lost = false
    mockIPC((name, args) => {
      const answer = host.handler(name, args)
      if (name === command && !lost) {
        lost = true
        between(host)
        throw refusal("persistence_failure")
      }
      return answer
    })
    return host
  }

  it(
    "a Retry of a camera edit after a lost reply resends the held save and keeps a rename saved elsewhere, even after the page reads again",
    async () => {
      const host = loseFirstReply("library_save_camera", (host) => {
        const camera = host.state.cameras.find((c) => c.id === "cam-1")
        if (!camera) throw new Error("the first save committed")
        host.handler("library_save_camera", { input: { ...camera, model: "Theirs" }, expectedRevision: camera.revision, submissionId: crypto.randomUUID() })
      })
      const { user, client } = renderAt("/settings/equipment")
      const row = await screen.findByRole("rowheader", { name: "ASI2600MM" })
      await user.click(within(row.closest("tr") as HTMLElement).getByRole("button", { name: new RegExp("ASI2600MM") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      const model = within(dialog).getByRole("textbox", { name: m.equipment_camera() })
      await user.clear(model)
      await user.type(model, "Mine")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // The page reads the renamed camera at its new revision before the Retry.
      await act(() => client.invalidateQueries())
      await waitFor(() => expect(host.sent("library_list_cameras").length).toBeGreaterThan(1))
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.cameras.find((c) => c.id === "cam-1")?.model).toBe("Theirs")
      const sent = host.sent("library_save_camera").filter((args) => (args.input as { model: string }).model === "Mine")
      expect(sent).toHaveLength(2)
      expect(sent[1]).toEqual(sent[0])
      const ids = host.submissionIds("library_save_camera")
      expect(ids[2]).toBe(ids[0])
    },
    TEST_MS,
  )

  it(
    "a Retry of a rig edit after a lost reply resends the held save and keeps a rename saved elsewhere, even after the page reads again",
    async () => {
      const host = loseFirstReply("library_save_equipment", (host) => {
        const rig = host.state.rigs[0]
        if (!rig) throw new Error("the first save committed")
        host.handler("library_save_equipment", { equipment: { ...rig.equipment, name: "Theirs" }, expectedRevision: rig.equipment.decisionRevision, submissionId: crypto.randomUUID() })
      })
      const { user, client } = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: new RegExp("RedCat 51") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      const name = within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })
      await user.clear(name)
      await user.type(name, "Mine")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      await act(() => client.invalidateQueries())
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.equipment.name).toBe("Theirs")
      const sent = host.sent("library_save_equipment").filter((args) => (args.equipment as { name: string }).name === "Mine")
      expect(sent).toHaveLength(2)
      expect(sent[1]).toEqual(sent[0])
      const ids = host.submissionIds("library_save_equipment")
      expect(ids[2]).toBe(ids[0])
    },
    TEST_MS,
  )

  it(
    "a failed read after a settled Retry locks the dialog until Reload, which shows the rig as saved",
    async () => {
      const { host, user, dialog } = await lostReplyThen(() => {})
      const ha = within(dialog).getAllByRole("group")[0] as HTMLElement
      await user.click(within(ha).getByRole("checkbox", { name: "R" }))
      // The replay settles, then the rig cannot be read.
      const reads = host.sent("library_list_rig_filters").length
      mockIPC((command, args) => {
        if (command === "library_list_rig_filters" && host.sent("library_list_rig_filters").length === reads) {
          host.handler(command, args)
          throw refusal("persistence_failure")
        }
        return host.handler(command, args)
      })
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(screen.getByRole("dialog")).toBe(dialog)
      // Nothing can be edited, removed, added or saved until Reload.
      expect(within(ha).getByRole("checkbox", { name: "R" })).toHaveAttribute("aria-disabled", "true")
      expect(within(ha).getByRole("textbox", { name: m.equipment_name() })).toBeDisabled()
      expect(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "1" }) })).toBeDisabled()
      expect(within(dialog).queryByRole("button", { name: m.equipment_add_filter() })).not.toBeInTheDocument()
      expect(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) })).toHaveAttribute("aria-disabled", "true")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(host.sent("rig_filters_save")).toHaveLength(2)
      // Reload rebuilds the draft from the rig as saved: the R typed after the lost reply is not on it.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_reload_filters() }))
      await waitFor(() => expect(within(dialog).getByRole("button", { name: m.equipment_add_filter() })).toBeInTheDocument())
      expect(screen.getByRole("dialog")).toBe(dialog)
      expectDraftIsRig(dialog, host)
      expect(within(within(dialog).getAllByRole("group")[0] as HTMLElement).getByRole("checkbox", { name: "R" })).not.toBeChecked()
      expect(host.sent("rig_filters_save")).toHaveLength(2)
      expect(host.state.rigs[0]?.filters.filters.map((f) => [f.name, f.bands])).toEqual([["Ha", ["Ha"]], ["OIII 3nm", ["OIII"]]])
    },
    TEST_MS,
  )

  it(
    "a Retry after a lost reply reports a conflict when the filter was renamed elsewhere and also here",
    async () => {
      const { host, user, dialog } = await lostReplyThen((host) => {
        const created = host.state.rigs[0]?.filters.filters.find((f) => f.name === "OIII 3nm")
        if (!created) throw new Error("the first save committed")
        host.handler("library_save_filter", { input: { ...created, name: "Saved elsewhere" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
      })
      const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
      const name = within(added).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "Typed here")
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(screen.getByRole("dialog")).toBeInTheDocument()
      expect(within(dialog).getByDisplayValue("Typed here")).toBeInTheDocument()
      expect(host.sent("rig_filters_save")).toHaveLength(2)
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "Saved elsewhere"])
    },
    TEST_MS,
  )

  it(
    "a Retry after a lost reply reports a conflict for an edit of a filter another save deselected, and keeps it off the rig",
    async () => {
      const { host, user, dialog } = await lostReplyThen((host) => {
        const rig = host.state.rigs[0]
        const created = rig?.filters.filters.find((f) => f.name === "OIII 3nm")
        if (!rig || !created) throw new Error("the first save committed")
        const ha = rig.filters.filters.filter((f) => f.id !== created.id).map((f) => ({ ...f, createId: null }))
        host.handler("rig_filters_save", { equipmentId: rig.equipment.id, filters: ha, expectedRevision: rig.filters.revision, edits: [], submissionId: crypto.randomUUID() })
      })
      const after = host.state.rigs[0]?.filters
      const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
      const name = within(added).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "Typed here")
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(screen.getByRole("dialog")).toBeInTheDocument()
      expect(within(dialog).getByDisplayValue("Typed here")).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters).toEqual(after)
    },
    TEST_MS,
  )

  it(
    "a Retry after a lost reply reports a conflict when the user removed a filter another writer renamed, and writes no list",
    async () => {
      const { host, user, dialog } = await lostReplyThen((host) => {
        const created = host.state.rigs[0]?.filters.filters.find((f) => f.name === "OIII 3nm")
        if (!created) throw new Error("the first save committed")
        host.handler("library_save_filter", { input: { ...created, name: "Saved elsewhere" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
      })
      // After the failed reply the user removes the filter the other writer renamed.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "2" }) }))
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // Both writers' saved state stays: the rename, and the filter on the rig. The retry resent the lost save only.
      expect(host.sent("rig_filters_save")).toHaveLength(2)
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "Saved elsewhere"])
      expect(within(dialog).queryByDisplayValue("Saved elsewhere")).not.toBeInTheDocument()
      // Saving again, over the rename as read, takes the filter off.
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha"])
    },
    TEST_MS,
  )

  it(
    "reports a conflict before any list write when the user removed a filter another writer renamed",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      await user.click(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "1" }) }))
      const ha = host.state.rigs[0]?.filters.filters[0]
      if (!ha) throw new Error("the rig lists Ha")
      host.handler("library_save_filter", { input: { ...ha, name: "H-alpha" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("rig_filters_save")).toEqual([])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["H-alpha"])
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
    },
    TEST_MS,
  )

  it(
    "reports a conflict and keeps the filter on the rig when another writer renames it after the dialog read, before the write",
    async () => {
      const host = serve()
      let renamed = false
      mockIPC((command, args) => {
        // The rename lands after every read the dialog made, just before the host write.
        if (command === "rig_filters_save" && !renamed) {
          renamed = true
          const ha = host.state.rigs[0]?.filters.filters[0]
          if (!ha) throw new Error("the rig lists Ha")
          host.handler("library_save_filter", { input: { ...ha, name: "H-alpha" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
        }
        return host.handler(command, args)
      })
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      await user.click(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "1" }) }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(screen.getByRole("dialog")).toBe(dialog)
      // The removal went with the record revision the dialog read; the rig keeps the renamed filter.
      expect(host.sent("rig_filters_save")[0]?.removed).toEqual([{ id: "f-ha", revision: 1 }])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["H-alpha"])
      // The local removal stays; an explicit Save over the rename as read takes the filter off.
      expect(within(dialog).queryByDisplayValue("H-alpha")).not.toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save")[1]?.removed).toEqual([{ id: "f-ha", revision: 2 }])
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
    },
    TEST_MS,
  )

  it(
    "a saved list whose reread failed locks Remove until Reload, and a Remove after Reload goes over the rename read",
    async () => {
      const host = serve()
      let failRead = false
      let saved = false
      mockIPC((command, args) => {
        const answer = host.handler(command, args)
        if (command === "rig_filters_save" && !saved) {
          saved = true
          // The save commits and answers; another writer renames the new filter, and the follow-up read fails.
          const created = host.state.rigs[0]?.filters.filters.find((f) => f.name === "OIII 3nm")
          if (!created) throw new Error("the save committed")
          host.handler("library_save_filter", { input: { ...created, name: "Saved elsewhere" }, expectedRevision: 1, submissionId: crypto.randomUUID() })
          failRead = true
          return answer
        }
        if (command === "library_list_rig_filters" && failRead) {
          failRead = false
          throw refusal("persistence_failure")
        }
        return answer
      })
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      await addFilter(user, dialog, "OIII 3nm", "OIII")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(host.sent("rig_filters_save")).toHaveLength(1)
      // Remove does nothing until Reload.
      const removeSecond = within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "2" }) })
      expect(removeSecond).toBeDisabled()
      await user.click(removeSecond)
      expect(within(dialog).getByDisplayValue("OIII 3nm")).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.equipment_reload_filters() }))
      expect(await within(dialog).findByDisplayValue("Saved elsewhere")).toBeInTheDocument()
      expectDraftIsRig(dialog, host)
      // The user removes the renamed filter as read, and saves.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "2" }) }))
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const created = host.sent("rig_filters_save")[0]?.filters as { createId: string | null }[] | undefined
      expect(host.sent("rig_filters_save")).toHaveLength(2)
      expect(host.sent("rig_filters_save")[1]?.removed).toEqual([{ id: created?.[1]?.createId, revision: 2 }])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha"])
    },
    TEST_MS,
  )

  it(
    "a kept edit a saved list put back on the rig, after its reread failed, can be removed only after Reload, which shows it as saved",
    async () => {
      const host = serve()
      let saves = 0
      let failRead = false
      mockIPC((command, args) => {
        if (command === "library_list_rig_filters" && failRead) {
          failRead = false
          throw refusal("persistence_failure")
        }
        const answer = host.handler(command, args)
        // The first save to commit (the Retry that puts the kept edit back) answers; its follow-up read fails.
        if (command === "rig_filters_save" && ++saves === 1) failRead = true
        return answer
      })
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      // Elsewhere: Ha is taken off this rig. Save conflicts and keeps the edit, off the rig.
      const rig = host.state.rigs[0]
      if (!rig) throw new Error("fixture rig")
      host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [], expectedRevision: rig.filters.revision, edits: [], submissionId: crypto.randomUUID() })
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) })).toBeEnabled())
      expect(name).toHaveValue("H-alpha")
      // Retry saves H-alpha back on the rig; the reread fails, and the dialog locks.
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["H-alpha"])
      expect(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "1" }) })).toBeDisabled()
      // Reload shows the rig as saved; Remove and Save then take the filter off at the revision read.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_reload_filters() }))
      await waitFor(() => expect(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "1" }) })).toBeEnabled())
      expectDraftIsRig(dialog, host)
      await user.click(within(dialog).getByRole("button", { name: m.equipment_remove_filter({ n: "1" }) }))
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const sent = host.sent("rig_filters_save")
      // The other writer's save, the conflict, the Retry, then the Save after Reload.
      expect(sent).toHaveLength(4)
      expect(sent[3]?.removed).toEqual([{ id: "f-ha", revision: 2 }])
      expect(sent[3]?.filters).toEqual([])
      expect(sent[3]?.edits).toEqual([])
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
    },
    TEST_MS,
  )

  /** Rename Ha, take it off the rig elsewhere, Save (conflict, edit kept), then undo the rename. */
  async function keptEditUndone(user: ReturnType<typeof userEvent.setup>, host: ReturnType<typeof serve>) {
    const dialog = await openRigFilters(user)
    const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
    await user.clear(name)
    await user.type(name, "H-alpha")
    const rig = host.state.rigs[0]
    if (!rig) throw new Error("fixture rig")
    host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [], expectedRevision: rig.filters.revision, edits: [], submissionId: crypto.randomUUID() })
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
    await waitFor(() => expect(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) })).toBeEnabled())
    await user.clear(name)
    await user.type(name, "Ha")
    return { dialog, name }
  }

  it(
    "a Retry of a saved empty list whose reread failed locks the kept row until Reload: no silent close, no lost edit",
    async () => {
      const host = serve()
      let saves = 0
      let failRead = false
      mockIPC((command, args) => {
        if (command === "library_list_rig_filters" && failRead) {
          failRead = false
          throw refusal("persistence_failure")
        }
        const answer = host.handler(command, args)
        // The first save to commit (the empty list after the undo; the conflict throws) answers; its follow-up read fails.
        if (command === "rig_filters_save" && ++saves === 1) failRead = true
        return answer
      })
      const { user } = renderAt("/settings/equipment")
      const { dialog, name } = await keptEditUndone(user, host)
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
      // The kept row cannot take a new edit, and Save does nothing: the dialog stays.
      expect(name).toBeDisabled()
      await user.type(name, "Renamed after save")
      expect(name).toHaveValue("Ha")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(screen.getByRole("dialog")).toBe(dialog)
      // The other writer's save, the conflict and the empty list: nothing since.
      expect(host.sent("rig_filters_save")).toHaveLength(3)
      // Reload shows the rig as saved: no filters.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_reload_filters() }))
      expect(await within(dialog).findByText(m.tonight_no_filters())).toBeInTheDocument()
      expectDraftIsRig(dialog, host)
      expect(screen.getByRole("dialog")).toBe(dialog)
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
    },
    TEST_MS,
  )

  it(
    "an edit of a kept row after a lost reply that left it out is kept through the Retry, and the next Save saves it",
    async () => {
      const host = serve()
      let saves = 0
      mockIPC((command, args) => {
        const answer = host.handler(command, args)
        // The first save to commit (the empty list after the undo; the conflict throws) loses its reply.
        if (command === "rig_filters_save" && ++saves === 1) throw refusal("persistence_failure")
        return answer
      })
      const { user } = renderAt("/settings/equipment")
      const { dialog, name } = await keptEditUndone(user, host)
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
      // After the lost reply the user types into the kept row the save left out.
      await user.clear(name)
      await user.type(name, "Renamed after save")
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(screen.getByRole("dialog")).toBe(dialog)
      expect(within(dialog).getByDisplayValue("Renamed after save")).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters.filters).toEqual([])
      // The next explicit Save puts the renamed filter back on the rig.
      await waitFor(() => expect(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) })).toBeEnabled())
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters.map((f) => [f.id, f.name])).toEqual([["f-ha", "Renamed after save"]])
    },
    TEST_MS,
  )

  it.each(["camera", "rig", "filters"] as const)(
    "an open %s dialog keeps its record and edits when a refresh no longer lists the record, and says it was deleted elsewhere",
    async (kind) => {
      const host = serve()
      const { user, client } = renderAt("/settings/equipment")
      const name = kind === "camera" ? "ASI2600MM" : "RedCat 51"
      let dialog: HTMLElement
      if (kind === "filters") dialog = await openRigFilters(user)
      else {
        const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
        await user.click(within(row).getByRole("button", { name: new RegExp(name) }))
        await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
        dialog = await screen.findByRole("dialog")
      }
      const field =
        kind === "camera"
          ? within(dialog).getByRole("textbox", { name: m.equipment_camera_alias() })
          : kind === "rig"
            ? within(dialog).getByRole("textbox", { name: m.equipment_telescope() })
            : within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(field)
      await user.type(field, "Typed here")
      // Deleted elsewhere, then the page reads again.
      if (kind === "camera") host.handler("library_delete_camera", { cameraId: "cam-1", expectedRevision: 3 })
      else host.handler("library_delete_equipment", { equipmentId: "rig-1", expectedRevision: 4 })
      await act(async () => {
        await client.invalidateQueries()
      })
      await waitFor(() => expect(screen.queryByRole("rowheader", { name })).not.toBeInTheDocument())
      expect(within(dialog).getByText(m.equipment_deleted_elsewhere({ name }))).toBeInTheDocument()
      expect(screen.getByRole("dialog")).toBe(dialog)
      expect(field).toHaveValue("Typed here")
      // Save never recreates it: the library refuses, and the dialog keeps the edits.
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent(kind === "camera" ? "library_save_camera" : kind === "rig" ? "library_save_equipment" : "rig_filters_save")).toHaveLength(1))
      expect(screen.getByRole("dialog")).toBe(dialog)
      expect(field).toHaveValue("Typed here")
      if (kind === "camera") expect(host.state.cameras).toEqual([])
      else expect(host.state.rigs).toEqual([])
    },
    TEST_MS,
  )

  it(
    "a list save refused before it writes keeps the unsaved filter, and Retry adds it once",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const added = await addFilter(user, dialog, "OIII 3nm", "OIII")
      host.fail("rig_filters_save", "persistence_failure")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha"])
      expect(within(added).getByRole("textbox", { name: m.equipment_name() })).toHaveValue("OIII 3nm")
      expect(within(added).getByRole("textbox", { name: m.equipment_matches_filter() })).toHaveValue("OIII")
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const sent = host.sent("rig_filters_save") as { filters: { createId: string | null }[] }[]
      expect(sent.map((args) => args.filters[1]?.createId)).toEqual([sent[0]?.filters[1]?.createId, sent[0]?.filters[1]?.createId])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha", "OIII 3nm"])
    },
    TEST_MS,
  )

  it(
    "keeps a rig's filter edits through a stale revision and saves them over the revision read again",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Someone else saved the list since the page read it.
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, filters: { ...rig.filters, revision: 5 } }]
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      expect(name).toHaveValue("H-alpha")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(host.sent("rig_filters_save").map((args) => args.expectedRevision)).toEqual([2, 5]))
      // The rename goes with each list save as the record's edit, only the changed field, saved once.
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([
        [{ id: "f-ha", revision: 1, name: "H-alpha", matchValues: null, bands: null }],
        [{ id: "f-ha", revision: 1, name: "H-alpha", matchValues: null, bands: null }],
      ])
      expect(host.sent("library_save_filter")).toEqual([])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["H-alpha"])
    },
    TEST_MS,
  )

  it(
    "never overwrites a filter record edited elsewhere since the dialog opened",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Another rig's dialog renames the shared filter after this one opened.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"] }, expectedRevision: 1 })
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // Revision 0 because the name no longer reads as opened: the library refuses it.
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 0, name: "H-alpha", matchValues: null, bands: null }]])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha 3nm"])
    },
    TEST_MS,
  )

  it(
    "never sends a filter the user left untouched, even after the rig is read again",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Elsewhere: the shared filter is renamed and the list saved, so this Save is refused and the rig read again.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"] }, expectedRevision: 1 })
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, filters: { ...rig.filters, revision: 5 } }]
      await user.click(within(dialog).getByRole("button", { name: m.equipment_add_filter() }))
      const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
      await user.type(within(added).getByRole("textbox", { name: m.equipment_name() }), "OIII")
      await user.type(within(added).getByRole("textbox", { name: m.equipment_matches_filter() }), "OIII")
      await user.click(within(added).getByRole("checkbox", { name: "OIII" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // The parent rig now reads Ha 3nm; the dialog's untouched draft still says Ha.
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[], []])
      expect(host.sent("library_save_filter")).toHaveLength(1)
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["Ha 3nm", "OIII"])
    },
    TEST_MS,
  )

  it(
    "a Retry after a conflict keeps a shared field the user left untouched as edited elsewhere",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Elsewhere: the shared filter is renamed and the list saved, so this Save is refused.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"] }, expectedRevision: 1 })
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, filters: { ...rig.filters, revision: 5 } }]
      const first = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })
      await user.click(within(first).getByRole("checkbox", { name: "R" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // The untouched name now reads as saved elsewhere.
      expect(await within(first).findByDisplayValue("Ha 3nm")).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([
        [{ id: "f-ha", revision: 2, name: null, matchValues: null, bands: ["R", "Ha"] }],
        [{ id: "f-ha", revision: 2, name: null, matchValues: null, bands: ["R", "Ha"] }],
      ])
      expect(host.state.rigs[0]?.filters.filters).toEqual([{ id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["R", "Ha"] }])
    },
    TEST_MS,
  )

  it(
    "never drops a filter another save added after the dialog opened, even once the page has read it",
    async () => {
      const host = serve()
      const { user, client } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Elsewhere: OIII is added to this rig's list, and the page reads the rig again before Save.
      host.handler("rig_filters_save", {
        equipmentId: "rig-1",
        filters: [
          { id: "f-ha", name: "Ha", matchValues: ["Ha"], bands: ["Ha"] },
          { id: null, createId: "f-oiii", name: "OIII", matchValues: ["OIII"], bands: ["OIII"] },
        ],
        expectedRevision: 2,
        edits: [],
      })
      await act(() => client.invalidateQueries())
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // The filter added elsewhere joins the draft; the rename stays.
      expect(await within(dialog).findByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })).toBeInTheDocument()
      expect(name).toHaveValue("H-alpha")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.expectedRevision)).toEqual([2, 2, 3])
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["H-alpha", "OIII"])
    },
    TEST_MS,
  )

  it(
    "a Retry after a conflict sends no edit the user undid and keeps the shared field as saved elsewhere",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const first = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })
      const name = within(first).getByRole("textbox", { name: m.equipment_name() })
      // Typed, then undone: the name reads as opened again.
      await user.type(name, "x")
      await user.type(name, "{Backspace}")
      expect(name).toHaveValue("Ha")
      // Elsewhere: the shared filter is renamed and the list saved, so this Save is refused.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"] }, expectedRevision: 1 })
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, filters: { ...rig.filters, revision: 5 } }]
      await user.click(within(first).getByRole("checkbox", { name: "R" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // The undone name is refreshed from the record as saved elsewhere.
      expect(await within(first).findByDisplayValue("Ha 3nm")).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([
        [{ id: "f-ha", revision: 2, name: null, matchValues: null, bands: ["R", "Ha"] }],
        [{ id: "f-ha", revision: 2, name: null, matchValues: null, bands: ["R", "Ha"] }],
      ])
      expect(host.state.rigs[0]?.filters.filters).toEqual([{ id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["R", "Ha"] }])
    },
    TEST_MS,
  )

  it(
    "a Retry after a conflict keeps the list order another save put a filter in",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Elsewhere: OIII is saved BEFORE Ha in this rig's list.
      host.handler("rig_filters_save", {
        equipmentId: "rig-1",
        filters: [
          { id: null, createId: "f-oiii", name: "OIII", matchValues: ["OIII"], bands: ["OIII"] },
          { id: "f-ha", name: "Ha", matchValues: ["Ha"], bands: ["Ha"] },
        ],
        expectedRevision: 2,
        edits: [],
      })
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(await within(dialog).findByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })).toBeInTheDocument()
      expect(name).toHaveValue("H-alpha")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["OIII", "H-alpha"])
    },
    TEST_MS,
  )

  it(
    "never overwrites FILTER values saved elsewhere as one value that joins the old two",
    async () => {
      const host = serve()
      const [rig] = host.state.rigs
      if (!rig) throw new Error("fixture rig")
      host.state.rigs = [{ ...rig, filters: { ...rig.filters, filters: [{ id: "f-ha", name: "Ha", matchValues: ["Ha", "H-alpha"], bands: ["Ha"] }] } }]
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      // Elsewhere: the two values become one value holding a newline, a distinct saved value.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha", matchValues: ["Ha\nH-alpha"], bands: ["Ha"] }, expectedRevision: 1 })
      const values = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_matches_filter() })
      await user.clear(values)
      await user.type(values, "local")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 0, name: null, matchValues: ["local"], bands: null }]])
      expect(host.state.rigs[0]?.filters.filters[0]?.matchValues).toEqual(["Ha\nH-alpha"])
    },
    TEST_MS,
  )

  it(
    "a Retry after a conflict saves an edit of a filter renamed elsewhere and removed from this rig but kept by another",
    async () => {
      const host = serve()
      const [rig] = host.state.rigs
      if (!rig) throw new Error("fixture rig")
      const other: Rig = { ...rig, equipment: { ...rig.equipment, id: "rig-2", name: "Askar 107" }, filters: { ...rig.filters, equipmentId: "rig-2", revision: 1 } }
      host.state.rigs = [rig, other]
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      // Elsewhere: the shared filter is renamed, then taken off this rig; the other rig still selects it.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"] }, expectedRevision: 1 })
      host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [], expectedRevision: 2, edits: [] })
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      expect(name).toHaveValue("H-alpha")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      // The Retry compares against the record as read after the conflict, revision 2, so it commits.
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([
        [],
        [{ id: "f-ha", revision: 0, name: "H-alpha", matchValues: null, bands: null }],
        [{ id: "f-ha", revision: 2, name: "H-alpha", matchValues: null, bands: null }],
      ])
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.name))).toEqual([["H-alpha"], ["H-alpha"]])
    },
    TEST_MS,
  )

  it(
    "appending a FILTER value keeps a saved value that holds a line break",
    async () => {
      const host = serve()
      const [rig] = host.state.rigs
      if (!rig) throw new Error("fixture rig")
      host.state.rigs = [{ ...rig, filters: { ...rig.filters, filters: [{ id: "f-ha", name: "Ha", matchValues: ["Ha\nH-alpha", "H\rb"], bands: ["Ha"] }] } }]
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const values = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_matches_filter() })
      expect(values).toHaveValue("Ha\\nH-alpha, H\\rb")
      await user.type(values, ", new")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 1, name: null, matchValues: ["Ha\nH-alpha", "H\rb", "new"], bands: null }]])
      expect(host.state.rigs[0]?.filters.filters[0]?.matchValues).toEqual(["Ha\nH-alpha", "H\rb", "new"])
    },
    TEST_MS,
  )

  it(
    "appending a FILTER value keeps a saved value's edge characters and trims typed ones as the writer does",
    async () => {
      const host = serve()
      const [rig] = host.state.rigs
      if (!rig) throw new Error("fixture rig")
      // U+FEFF is not whitespace to the writer (Rust's trim) but is to JavaScript's trim.
      host.state.rigs = [{ ...rig, filters: { ...rig.filters, filters: [{ id: "f-ha", name: "Ha", matchValues: ["\uFEFFHa", "Ha\nH-alpha", "H\rb", "a,b", "c\\d"], bands: ["Ha"] }] } }]
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const values = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_matches_filter() })
      expect(values).toHaveValue("\uFEFFHa, Ha\\nH-alpha, H\\rb, a\\,b, c\\\\d")
      // U+0085 is whitespace to the writer but not to JavaScript's trim.
      await user.type(values, ", new, \u0085x\u0085")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const saved = ["\uFEFFHa", "Ha\nH-alpha", "H\rb", "a,b", "c\\d", "new", "x"]
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 1, name: null, matchValues: saved, bands: null }]])
      expect(host.state.rigs[0]?.filters.filters[0]?.matchValues).toEqual(saved)
    },
    TEST_MS,
  )

  it(
    "a renamed filter keeps a leading U+FEFF, as the writer does",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "\uFEFFH-alpha\u0085")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 1, name: "\uFEFFH-alpha", matchValues: null, bands: null }]])
    },
    TEST_MS,
  )

  /** Two rigs share f-ha, saved as `saved`; the dialog of rig-1 is open. */
  async function sharedFilter(saved: Partial<RigFilter>, fold: ReadonlyMap<string, string> = new Map()) {
    const host = serve(undefined, fold)
    const [rig] = host.state.rigs
    if (!rig) throw new Error("fixture rig")
    const ha: RigFilter = { id: "f-ha", name: "Ha", matchValues: ["Ha"], bands: ["Ha"], ...saved }
    const other: Rig = { ...rig, equipment: { ...rig.equipment, id: "rig-2", name: "Askar 107" }, filters: { equipmentId: "rig-2", revision: 1, filters: [ha] } }
    host.state.rigs = [{ ...rig, filters: { ...rig.filters, filters: [ha] } }, other]
    const { user } = renderAt("/settings/equipment")
    const dialog = await openRigFilters(user)
    const group = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) }))
    const save = () => user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
    const record = () => host.handler("library_list_filters", {}) as RigFilter[]
    return { host, user, dialog, group, save, record }
  }

  it(
    "a repeated spelling appended to a shared filter changes nothing, and Retry keeps a value added elsewhere",
    async () => {
      const { host, user, dialog, group, save, record } = await sharedFilter({ matchValues: ["Hé"] })
      await user.type(group.getByRole("textbox", { name: m.equipment_matches_filter() }), ", He\u0301")
      // Elsewhere: IR added to the record, and this rig's list saved again, so this Save conflicts.
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha", matchValues: ["Hé", "IR"], bands: ["Ha"] }, expectedRevision: 1 })
      host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [{ id: "f-ha", name: "Ha", matchValues: ["Hé", "IR"], bands: ["Ha"] }], expectedRevision: 2, edits: [] })
      await save()
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(group.getByRole("textbox", { name: m.equipment_matches_filter() })).toHaveValue("Hé, IR"))
      await save()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").at(-1)?.edits).toEqual([])
      expect(record().find((f) => f.id === "f-ha")?.matchValues).toEqual(["Hé", "IR"])
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.matchValues))).toEqual([[["Hé", "IR"]], [["Hé", "IR"]]])
    },
    TEST_MS,
  )

  it(
    "a repeated spelling appended to a filter another save took off this rig does not keep it on the list",
    async () => {
      const { host, user, dialog, group, save } = await sharedFilter({ matchValues: ["Hé"] })
      await user.type(group.getByRole("textbox", { name: m.equipment_matches_filter() }), ", He\u0301")
      host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [], expectedRevision: 2, edits: [] })
      await save()
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(within(dialog).queryByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).not.toBeInTheDocument())
      await save()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.id))).toEqual([[], ["f-ha"]])
    },
    TEST_MS,
  )

  it(
    "a spelling only the writer's newer Unicode tables fold changes nothing, and Retry keeps a value added elsewhere",
    async () => {
      // The writer folds U+E000 into U+E001; this webview's tables keep them
      // apart, as a Unicode 16 webview keeps U+16EA0 and U+16EBB apart.
      const { host, user, dialog, group, save, record } = await sharedFilter({ matchValues: ["\uE001"] }, new Map([["\uE000", "\uE001"]]))
      await user.type(group.getByRole("textbox", { name: m.equipment_matches_filter() }), ", \uE000")
      host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha", matchValues: ["\uE001", "IR"], bands: ["Ha"] }, expectedRevision: 1 })
      host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [{ id: "f-ha", name: "Ha", matchValues: ["\uE001", "IR"], bands: ["Ha"] }], expectedRevision: 2, edits: [] })
      await save()
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(group.getByRole("textbox", { name: m.equipment_matches_filter() })).toHaveValue("\uE001, IR"))
      await save()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").at(-1)?.edits).toEqual([])
      expect(record().find((f) => f.id === "f-ha")?.matchValues).toEqual(["\uE001", "IR"])
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.matchValues))).toEqual([[["\uE001", "IR"]], [["\uE001", "IR"]]])
    },
    TEST_MS,
  )

  it(
    "a typed or pasted backslash before an undefined escape is saved as typed, in a name and a FILTER value",
    async () => {
      const { host, user, group, record } = await sharedFilter({})
      await user.type(group.getByRole("textbox", { name: m.equipment_name() }), "\\X")
      const values = group.getByRole("textbox", { name: m.equipment_matches_filter() })
      await user.click(values)
      ;(values as HTMLInputElement).setSelectionRange(2, 2)
      await user.paste(", O\\III\\")
      await user.click(screen.getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 1, name: "Ha\\X", matchValues: ["Ha", "O\\III\\"], bands: null }]])
      expect(record().find((f) => f.id === "f-ha")).toMatchObject({ name: "Ha\\X", matchValues: ["Ha", "O\\III\\"] })
    },
    TEST_MS,
  )

  it(
    "appending to a saved name keeps its line breaks, shown escaped in the one-line field",
    async () => {
      const { host, user, group, record } = await sharedFilter({ name: "Ha\r\n3nm\\" })
      const name = group.getByRole("textbox", { name: m.equipment_name() })
      expect(name).toHaveValue("Ha\\r\\n3nm\\\\")
      await user.type(name, " X")
      await user.click(screen.getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").map((args) => args.edits)).toEqual([[{ id: "f-ha", revision: 1, name: "Ha\r\n3nm\\ X", matchValues: null, bands: null }]])
      expect(record().find((f) => f.id === "f-ha")?.name).toBe("Ha\r\n3nm\\ X")
      expect(host.state.rigs.map((r) => r.filters.filters[0]?.name)).toEqual(["Ha\r\n3nm\\ X", "Ha\r\n3nm\\ X"])
    },
    TEST_MS,
  )

  /** Two rigs share f-ha; this rig's rename of it is refused because another save renamed it to `Ha 3nm` and took it off this rig. */
  async function renamedAndRemovedElsewhere() {
    const host = serve()
    const [rig] = host.state.rigs
    if (!rig) throw new Error("fixture rig")
    const other: Rig = { ...rig, equipment: { ...rig.equipment, id: "rig-2", name: "Askar 107" }, filters: { ...rig.filters, equipmentId: "rig-2", revision: 1 } }
    host.state.rigs = [rig, other]
    const { user } = renderAt("/settings/equipment")
    const dialog = await openRigFilters(user)
    const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
    await user.clear(name)
    await user.type(name, "H-alpha")
    host.handler("library_save_filter", { input: { id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"] }, expectedRevision: 1 })
    host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [], expectedRevision: 2, edits: [] })
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
    await waitFor(() => expect(host.sent("library_list_filters").length).toBeGreaterThan(1))
    expect(name).toHaveValue("H-alpha")
    /** Elsewhere: the other rig drops it and the record is deleted, as the library deletes one: explicitly, after its last rig. */
    const deleteElsewhere = () => {
      host.handler("rig_filters_save", { equipmentId: "rig-2", filters: [], expectedRevision: 1, edits: [] })
      host.handler("library_delete_filter", { filterId: "f-ha", expectedRevision: 2 })
    }
    const save = () => user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
    return { host, user, dialog, name, deleteElsewhere, save }
  }

  it(
    "a Retry of an edit of a filter deleted after the conflict refresh reads again and saves it as a new filter",
    async () => {
      const { host, dialog, name, deleteElsewhere, save } = await renamedAndRemovedElsewhere()
      deleteElsewhere()
      await save()
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_list_filters").length).toBeGreaterThan(3))
      expect(name).toHaveValue("H-alpha")
      await save()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").at(-1)).toEqual({
        equipmentId: "rig-1",
        filters: [{ id: null, createId: expect.any(String), name: "H-alpha", matchValues: ["Ha"], bands: ["Ha"] }],
        expectedRevision: 3,
        edits: [],
        removed: [],
      })
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.name))).toEqual([["H-alpha"], []])
      expect(host.state.rigs[0]?.filters.filters[0]?.id).not.toBe("f-ha")
    },
    TEST_MS,
  )

  it.each([
    ["kept by the other rig", false],
    ["then deleted", true],
  ])(
    "undoing the edit that kept a filter another save took off this rig does not select it again (%s)",
    async (_, deleted) => {
      const { host, user, name, deleteElsewhere, save } = await renamedAndRemovedElsewhere()
      await user.clear(name)
      await user.type(name, "Ha 3nm")
      if (deleted) deleteElsewhere()
      await save()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").at(-1)).toEqual({ equipmentId: "rig-1", filters: [], expectedRevision: 3, edits: [], removed: [] })
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.id))).toEqual([[], deleted ? [] : ["f-ha"]])
      expect(host.handler("library_list_filters", {})).toEqual(deleted ? [] : [{ id: "f-ha", name: "Ha 3nm", matchValues: ["Ha"], bands: ["Ha"], revision: 2 }])
    },
    TEST_MS,
  )

  it(
    "undoing an edit after a second refresh found its filter deleted does not add it as new",
    async () => {
      const { host, user, dialog, name, deleteElsewhere, save } = await renamedAndRemovedElsewhere()
      deleteElsewhere()
      await save()
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_list_filters").length).toBeGreaterThan(3))
      expect(name).toHaveValue("H-alpha")
      await user.clear(name)
      await user.type(name, "Ha 3nm")
      await save()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").at(-1)).toEqual({ equipmentId: "rig-1", filters: [], expectedRevision: 3, edits: [], removed: [] })
      expect(host.state.rigs.map((r) => r.filters.filters.map((f) => f.id))).toEqual([[], []])
      expect(host.handler("library_list_filters", {})).toEqual([])
    },
    TEST_MS,
  )

  it(
    "a Retry after a conflict saves an edit of a filter deleted elsewhere as a new filter",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "H-alpha")
      // Elsewhere: the filter is taken off its only rig, then its record is deleted.
      host.handler("rig_filters_save", { equipmentId: "rig-1", filters: [], expectedRevision: 2, edits: [] })
      host.handler("library_delete_filter", { filterId: "f-ha", expectedRevision: 1 })
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_list_rig_filters").length).toBeGreaterThan(1))
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save").at(-1)).toEqual({
        equipmentId: "rig-1",
        filters: [{ id: null, createId: expect.any(String), name: "H-alpha", matchValues: ["Ha"], bands: ["Ha"] }],
        expectedRevision: 3,
        edits: [],
        removed: [],
      })
      expect(host.state.rigs[0]?.filters.filters.map((f) => f.name)).toEqual(["H-alpha"])
    },
    TEST_MS,
  )

  it(
    "saving untouched filters sends no record edit and keeps a FILTER value with a comma on every rig",
    async () => {
      const host = serve()
      const [rig] = host.state.rigs
      if (!rig) throw new Error("fixture rig")
      const comma = { id: "f-ha", name: "Ha", matchValues: ["H,a", "H\\a"], bands: ["Ha"] as Rig["bands"] }
      const mine: Rig = { ...rig, filters: { ...rig.filters, filters: [comma] } }
      const other: Rig = { ...structuredClone(mine), equipment: { ...rig.equipment, id: "rig-2", name: "Esprit 100" } }
      host.state.rigs = [mine, { ...other, filters: { ...other.filters, equipmentId: "rig-2" } }]
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const first = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })
      expect(within(first).getByRole("textbox", { name: m.equipment_matches_filter() })).toHaveValue("H\\,a, H\\\\a")
      // A new filter's values split on unescaped commas only.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_add_filter() }))
      const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
      await user.type(within(added).getByRole("textbox", { name: m.equipment_name() }), "OIII")
      await user.type(within(added).getByRole("textbox", { name: m.equipment_matches_filter() }), "O\\,3, OIII")
      await user.click(within(added).getByRole("checkbox", { name: "OIII" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("rig_filters_save")).toEqual([
        {
          equipmentId: "rig-1",
          filters: [{ ...comma, createId: null }, { id: null, createId: expect.any(String), name: "OIII", matchValues: ["O,3", "OIII"], bands: ["OIII"] }],
          expectedRevision: 2,
          edits: [],
          removed: [],
        },
      ])
      expect(host.state.rigs.map((r) => r.filters.filters[0])).toEqual([comma, comma])
      expect(host.handler("library_list_filters", {})).toContainEqual({ ...comma, revision: 1 })
    },
    TEST_MS,
  )

  it(
    "a refused save changes no shared filter and no rig (PLAN-EQ-FR-06)",
    async () => {
      const host = serve()
      const [rig] = host.state.rigs
      if (!rig) throw new Error("fixture rig")
      const other: Rig = { ...structuredClone(rig), equipment: { ...rig.equipment, id: "rig-2", name: "Esprit 100" } }
      host.state.rigs = [rig, { ...other, filters: { ...other.filters, equipmentId: "rig-2" } }]
      const before = structuredClone(host.state.rigs)
      const { user } = renderAt("/settings/equipment")
      const dialog = await openRigFilters(user)
      const name = within(within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "1" }) })).getByRole("textbox", { name: m.equipment_name() })
      await user.clear(name)
      await user.type(name, "Ha 3nm")
      // A new filter matching the FILTER value Ha already matches: the library refuses the list.
      await user.click(within(dialog).getByRole("button", { name: m.equipment_add_filter() }))
      const added = within(dialog).getByRole("group", { name: m.equipment_filter_numbered({ n: "2" }) })
      await user.type(within(added).getByRole("textbox", { name: m.equipment_name() }), "Ha too")
      await user.type(within(added).getByRole("textbox", { name: m.equipment_matches_filter() }), "ha")
      await user.click(within(added).getByRole("checkbox", { name: "Ha" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      expect(host.sent("rig_filters_save")).toHaveLength(1)
      expect(host.sent("library_save_filter")).toEqual([])
      expect(host.state.rigs).toEqual(before)
      expect(host.handler("library_list_filters", {})).toEqual([{ id: "f-ha", name: "Ha", matchValues: ["Ha"], bands: ["Ha"], revision: 1 }])
    },
    TEST_MS,
  )

  async function chooseRemap(user: ReturnType<typeof userEvent.setup>) {
    const row = (await screen.findByRole("rowheader", { name: "Lights" })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp("Lights") }))
    await user.click(await screen.findByRole("menuitem", { name: named(m.location_remap()) }))
    return row
  }
  it(
    "names the Default archive and makes another Captures location the Default at the revision read, without a file change (J28 S1a)",
    async () => {
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), location("loc-2", "Cold", "captures")], workflow: { ...structuredClone(WORKFLOW), settings: { ...structuredClone(WORKFLOW).settings, storage: { lowSpacePercent: 10, defaultArchive: "loc-1" } } } }))
      const { user } = renderAt("/settings/locations")
      const section = (await screen.findByRole("heading", { name: m.location_default_archive() })).closest("section") as HTMLElement
      await waitFor(() => expect(within(section).getByText("Lights")).toBeInTheDocument())
      const row = (await screen.findByRole("rowheader", { name: "Cold" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: new RegExp("Cold") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_make_default()) }))
      await waitFor(() => expect(host.sent("archive_default_set")).toEqual([{ location: "loc-2", expectedRevision: 5 }]))
      await waitFor(() => expect(within(section).getByText("Cold")).toBeInTheDocument())
      // The new Default offers no Make default.
      const cold = (await screen.findByRole("rowheader", { name: "Cold" })).closest("tr") as HTMLElement
      await user.click(within(cold).getByRole("button", { name: new RegExp("Cold") }))
      await screen.findByRole("menuitem", { name: named(m.location_remap()) })
      expect(screen.queryByRole("menuitem", { name: named(m.settings_make_default()) })).toBeNull()
    },
  )

  it("says a failed read of the Default archive failed, never \"No default set\"; a read with none says so", async () => {
    const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
    host.fail("archive_destinations", "persistence_failure")
    renderAt("/settings/locations")
    const section = (await screen.findByRole("heading", { name: m.location_default_archive() })).closest("section") as HTMLElement
    expect(await within(section).findByText(m.home_read_failed())).toBeInTheDocument()
    expect(within(section).queryByText(m.location_default_archive_none())).toBeNull()
    cleanup()
    serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
    renderAt("/settings/locations")
    const read = (await screen.findByRole("heading", { name: m.location_default_archive() })).closest("section") as HTMLElement
    expect(await within(read).findByText(m.location_default_archive_none())).toBeInTheDocument()
  })

  // Read in the locale the test runs in, not when the suite is collected.
  const remapTitle = () => m.location_remap_title({ name: "Lights", path: "/Volumes/Cold-1/Lights" })
  const remapOne = () => m.location_remap_confirm({ count: 1, frames: formatCount(1) })

  it(
    "remaps a location only to a picked folder: Cancel sends nothing, a pick sends the path, Remap names the review's revision and the row reads the new folder",
    async () => {
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      const { user } = renderAt("/settings/locations")
      // Cancel in the native picker: no review, no remap, no dialog.
      await chooseRemap(user)
      await waitFor(() => expect(host.sent("library_pick_folder")).toHaveLength(1))
      expect(host.sent("library_review_remap")).toEqual([])
      expect(screen.queryByRole("dialog")).toBeNull()

      // The location changed since the page read it (revision 1): the review names the current revision.
      const [loc] = host.state.locations
      if (loc) host.state.locations = [{ ...loc, location: { ...loc.location, decisionRevision: 6 } }]
      host.state.picked = nativePath("/Volumes/Cold-1/Lights")
      const row = await chooseRemap(user)
      let dialog = await screen.findByRole("dialog", { name: remapTitle() })
      expect(host.sent("library_review_remap")).toEqual([{ locationId: "loc-1", proposedPath: nativePath("/Volumes/Cold-1/Lights") }])
      // Cancel in the review: nothing is applied.
      await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("library_apply_remap")).toEqual([])

      await chooseRemap(user)
      dialog = await screen.findByRole("dialog", { name: remapTitle() })
      await user.click(within(dialog).getByRole("button", { name: remapOne() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("library_apply_remap")).toEqual([{ reviewId: host.state.reviews[1]?.id, expectedRevision: 6 }])
      expect(await within(row).findByText("/Volumes/Cold-1/Lights")).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "gives an unreadable location Grant access, which re-picks its folder, and one whose folder can't be verified Re-point, which reviews a remap",
    async () => {
      const host = serve(
        catalog({
          locations: [location("loc-1", "Lights", "captures", { availability: "unreadable" }), location("loc-2", "Flats", "calibration", { availability: "identity_conflict" })],
        }),
      )
      const { user } = renderAt("/settings/locations")
      const menu = async (name: string) => {
        const row = (await screen.findByRole("rowheader", { name })).closest("tr") as HTMLElement
        await user.click(within(row).getByRole("button", { name: new RegExp(name) }))
        return row
      }
      host.state.picked = nativePath("/Volumes/Cold-1/Lights")

      const lights = await menu("Lights")
      expect(within(lights).getByText(m.status_unreadable())).toBeInTheDocument()
      expect(screen.queryByRole("menuitem", { name: named(m.verb_repoint()) })).toBeNull()
      await user.click(await screen.findByRole("menuitem", { name: named(m.verb_grant_access()) }))
      await waitFor(() => expect(host.sent("library_reselect_location")).toEqual([{ locationId: "loc-1", path: nativePath("/Volumes/Cold-1/Lights"), expectedDecisionRevision: 1 }]))
      expect(host.sent("library_review_remap")).toEqual([])

      const flats = await menu("Flats")
      expect(within(flats).getByText(m.status_unverified())).toBeInTheDocument()
      expect(screen.queryByRole("menuitem", { name: named(m.verb_grant_access()) })).toBeNull()
      expect(screen.queryByRole("menuitem", { name: named(m.location_choose_folder_again()) })).toBeNull()
      await user.click(await screen.findByRole("menuitem", { name: named(m.verb_repoint()) }))
      await waitFor(() => expect(host.sent("library_review_remap")).toEqual([{ locationId: "loc-2", proposedPath: nativePath("/Volumes/Cold-1/Lights") }]))
      expect(host.sent("library_reselect_location")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "LIB-FR-21: shows each location's frame count and footprint from the library, and unknown, not zero, when that read fails",
    async () => {
      const locations = [location("loc-1", "Lights", "captures"), location("loc-2", "Flats", "calibration")]
      const footprints = [
        { locationId: "loc-1", frameCount: 1234, footprintBytes: 61_000_000_000 },
        { locationId: "loc-2", frameCount: 0, footprintBytes: 0 },
      ]
      serve(catalog({ locations, footprints }))
      renderAt("/settings/locations")
      const lights = (await screen.findByRole("rowheader", { name: "Lights" })).closest("tr") as HTMLElement
      expect(screen.getByRole("columnheader", { name: m.location_col_frames() })).toBeInTheDocument()
      expect(screen.getByRole("columnheader", { name: m.location_col_footprint() })).toBeInTheDocument()
      expect(await within(lights).findByText(formatCount(1234))).toBeInTheDocument()
      expect(within(lights).getByText(formatBytes(61_000_000_000))).toBeInTheDocument()
      const flats = (await screen.findByRole("rowheader", { name: "Flats" })).closest("tr") as HTMLElement
      expect(within(flats).getByText(formatBytes(0))).toBeInTheDocument()
      cleanup()

      const host = serve(catalog({ locations, footprints }))
      host.fail("library_location_footprints", "persistence_failure")
      renderAt("/settings/locations")
      const failed = (await screen.findByRole("rowheader", { name: "Lights" })).closest("tr") as HTMLElement
      expect(within(failed).queryByText(formatCount(1234))).toBeNull()
      expect(within(failed).queryByText(formatBytes(0))).toBeNull()
    },
    TEST_MS,
  )

  it(
    "shows the volume's used space, saves the Low space share, refuses one outside 1 to 50, and the location's Low space badge follows the saved share",
    async () => {
      const capacity = 1_000_000_000_000
      const host = settingsHost(catalog({ locations: [location("loc-1", "Lights", "captures", { freeBytes: 150_000_000_000, usedBytes: 850_000_000_000, lowSpace: false })] }))
      // The library flags a location low under the saved share of its volume's capacity.
      mockIPC((command, args) => {
        const answer = host.handler(command, args)
        if (command !== "library_list_locations") return answer
        const share = host.state.workflow.settings.storage.lowSpacePercent
        return (answer as LocationState[]).map((s) => ({ ...s, location: { ...s.location, lowSpace: (s.location.freeBytes ?? 0) * 100 < capacity * share } }))
      })
      const { user } = renderAt("/settings/locations")
      const row = (await screen.findByRole("rowheader", { name: "Lights" })).closest("tr") as HTMLElement
      expect(within(row).getByText(m.import_free({ size: formatBytes(150_000_000_000) }))).toBeInTheDocument()
      expect(within(row).getByText(formatBytes(850_000_000_000))).toBeInTheDocument()
      expect(within(row).queryByText(m.status_low_space())).toBeNull()
      expect(await screen.findByText(m.settings_value_percent({ value: "10" }))).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.status_low_space() })
      const share = within(dialog).getByLabelText(label(m.settings_low_space_below(), m.settings_unit_percent()))
      await user.clear(share)
      await user.type(share, "51")
      expect(await within(dialog).findByText(m.settings_low_space_range())).toBeInTheDocument()
      expect(within(dialog).getByRole("button", { name: m.settings_save() })).toHaveAttribute("aria-disabled", "true")
      expect(host.sent("workflow_settings_save")).toEqual([])

      await user.clear(share)
      await user.type(share, "20")
      const reads = host.sent("library_list_locations").length
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const [sent] = host.sent("workflow_settings_save") as { settings: { storage: unknown }; expectedRevision: number }[]
      expect(sent).toMatchObject({ settings: { storage: { lowSpacePercent: 20 } }, expectedRevision: 5 })
      await waitFor(() => expect(host.sent("library_list_locations").length).toBeGreaterThan(reads))
      expect(await within(row).findByText(m.status_low_space())).toBeInTheDocument()
      expect(await screen.findByText(m.settings_value_percent({ value: "20" }))).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "reviews the folder again after a remap conflict, and Retry applies the fresh review",
    async () => {
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")], picked: nativePath("/Volumes/Cold-1/Lights") }))
      const { user } = renderAt("/settings/locations")
      await chooseRemap(user)
      const dialog = await screen.findByRole("dialog", { name: remapTitle() })
      host.fail("library_apply_remap", "conflict", "review")
      await user.click(within(dialog).getByRole("button", { name: remapOne() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_review_remap")).toHaveLength(2))
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${remapOne()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const [first, second] = host.sent("library_apply_remap").map((args) => args.reviewId)
      expect(first).toBe(host.state.reviews[0]?.id)
      expect(second).toBe(host.state.reviews[1]?.id)
      expect(second).not.toBe(first)
      expect(host.state.locations[0]?.location.path.display).toBe("/Volumes/Cold-1/Lights")
    },
    TEST_MS,
  )

  it(
    "shows the library's refusal of a remap's review and of the remap, and keeps the location's folder",
    async () => {
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")], picked: nativePath("/Volumes/Cold-1/Lights") }))
      const { user } = renderAt("/settings/locations")
      host.fail("library_review_remap", "access_denied", "none")
      const row = await chooseRemap(user)
      expect(await screen.findByText(m.action_failure_access_denied())).toBeInTheDocument()
      expect(screen.queryByRole("dialog")).toBeNull()

      host.fail("library_apply_remap", "identity_conflict", "none")
      await chooseRemap(user)
      const dialog = await screen.findByRole("dialog", { name: remapTitle() })
      await user.click(within(dialog).getByRole("button", { name: remapOne() }))
      expect(await within(dialog).findByText(m.action_failure_identity_conflict())).toBeInTheDocument()
      expect(host.state.locations[0]?.location.path.display).toBe("/Astro/Lights")
      expect(within(row).getByText("/Astro/Lights")).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "keeps Remap unavailable when the review blocks the folder or frames, and names each block",
    async () => {
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")], picked: nativePath("/Volumes/Cold-1/Lights") }))
      host.state.remapBlocked = [
        { assetId: null, reason: "collision", message: "overlaps NAS" },
        { assetId: "asset-2", reason: "drift", message: "changed" },
        { assetId: "asset-3", reason: "no_byte_proof", message: "offline" },
        { assetId: "asset-4", reason: "no_byte_proof", message: "offline" },
      ]
      const { user } = renderAt("/settings/locations")
      await chooseRemap(user)
      const dialog = await screen.findByRole("dialog", { name: remapTitle() })
      expect(within(dialog).getByText(m.location_remap_root_overlaps({ path: "/Volumes/Cold-1/Lights" }))).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_remap_drift({ count: 1, frames: formatCount(1) }))).toBeInTheDocument()
      expect(within(dialog).getByText(m.location_remap_no_proof({ count: 2, frames: formatCount(2) }))).toBeInTheDocument()
      const remap = within(dialog).getByRole("button", { name: remapOne() })
      expect(remap).toHaveAttribute("aria-disabled", "true")
      await user.click(remap)
      expect(host.sent("library_apply_remap")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "creates and edits cameras with their independent revision",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      await screen.findByRole("rowheader", { name: "ASI2600MM" })
      const [camera] = host.state.cameras
      const row = screen.getByRole("rowheader", { name: "ASI2600MM" }).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: new RegExp("ASI2600MM") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      const alias = within(dialog).getByRole("textbox", { name: m.equipment_camera_alias() })
      await user.clear(alias)
      await user.type(alias, "Guide camera")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("library_save_camera")).toEqual([{
        input: { id: camera?.id, model: "ASI2600MM", alias: "Guide camera", noDarks: false, noBias: false },
        expectedRevision: 3,
      }]))
      expect(host.state.cameras[0]?.alias).toBe("Guide camera")

      await user.click(screen.getByRole("button", { name: named(m.equipment_add_camera()) }))
      const add = await screen.findByRole("dialog")
      await user.type(within(add).getByRole("textbox", { name: m.equipment_camera() }), "ASI533MC")
      await user.click(within(add).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("library_save_camera")).toHaveLength(2))
      expect(host.sent("library_save_camera")[1]).toMatchObject({ input: { id: expect.any(String), model: "ASI533MC" }, expectedRevision: null })
      expect(await screen.findByRole("rowheader", { name: "ASI533MC" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "a Retry of an Add rig or Add camera save that committed but whose reply failed adds it once",
    async () => {
      const host = serve()
      const lost = new Set<string>()
      mockIPC((command, args) => {
        const answer = host.handler(command, args)
        if ((command === "library_save_equipment" || command === "library_save_camera") && !lost.has(command)) {
          lost.add(command)
          throw refusal("persistence_failure")
        }
        return answer
      })
      const { user } = renderAt("/settings/equipment")
      await user.click(await screen.findByRole("button", { name: named(m.settings_add_rig()) }))
      const rig = await screen.findByRole("dialog")
      await user.type(within(rig).getByRole("textbox", { name: m.equipment_rig_name() }), "Esprit 100")
      await user.click(within(rig).getByRole("button", { name: m.settings_save() }))
      expect(await within(rig).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      await user.click(within(rig).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(host.sent("library_save_equipment")).toHaveLength(2))
      const rigIds = host.sent("library_save_equipment").map((args) => (args.equipment as { id: string | null }).id)
      expect(rigIds[0]).toEqual(expect.any(String))
      expect(rigIds[1]).toBe(rigIds[0])
      expect(host.state.rigs.filter((r) => r.equipment.name === "Esprit 100")).toHaveLength(1)
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())

      await user.click(screen.getByRole("button", { name: named(m.equipment_add_camera()) }))
      const camera = await screen.findByRole("dialog")
      await user.type(within(camera).getByRole("textbox", { name: m.equipment_camera() }), "ASI533MC")
      await user.click(within(camera).getByRole("button", { name: m.settings_save() }))
      expect(await within(camera).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      await user.click(within(camera).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(host.sent("library_save_camera")).toHaveLength(2))
      const cameraIds = host.sent("library_save_camera").map((args) => (args.input as { id: string | null }).id)
      expect(cameraIds[0]).toEqual(expect.any(String))
      expect(cameraIds[1]).toBe(cameraIds[0])
      expect(host.state.cameras.filter((c) => c.model === "ASI533MC")).toHaveLength(1)
      // Each Retry sends the submission id of the save it retries.
      for (const command of ["library_save_equipment", "library_save_camera"]) {
        const ids = host.submissionIds(command)
        expect(ids[0]).toEqual(expect.any(String))
        expect(ids[1]).toBe(ids[0])
      }
    },
    TEST_MS,
  )

  it(
    "keeps camera edits after a stale revision and a library refusal",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const row = await screen.findByRole("rowheader", { name: "ASI2600MM" })
      await user.click(within(row.closest("tr") as HTMLElement).getByRole("button", { name: new RegExp("ASI2600MM") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      const model = within(dialog).getByRole("textbox", { name: m.equipment_camera() })
      await user.clear(model)
      await user.type(model, "ASI2600MM Pro")
      const current = host.state.cameras.find((camera) => camera.id === "cam-1")
      if (current) host.state.cameras = host.state.cameras.map((camera) => (camera === current ? { ...camera, revision: 8 } : camera))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_save_camera").map((args) => args.expectedRevision)).toEqual([3]))
      expect(within(dialog).getByRole("textbox", { name: m.equipment_camera() })).toHaveValue("ASI2600MM Pro")
      host.fail("library_save_camera", "invalid_input", "none")
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      await waitFor(() => expect(host.sent("library_save_camera").map((args) => args.expectedRevision)).toEqual([3, 8]))
      expect(within(dialog).getByRole("textbox", { name: m.equipment_camera() })).toHaveValue("ASI2600MM Pro")
    },
    TEST_MS,
  )
  it(
    "routes a camera refusal that names a field to that field",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/equipment")
      const row = await screen.findByRole("rowheader", { name: "ASI2600MM" })
      await user.click(within(row.closest("tr") as HTMLElement).getByRole("button", { name: new RegExp("ASI2600MM") }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      host.fail("library_save_camera", "invalid_input", "none", "alias")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.form_field_refused())).toBeInTheDocument()
      expect(within(dialog).getByRole("textbox", { name: m.equipment_camera_alias() })).toHaveAttribute("aria-invalid", "true")
      expect(within(dialog).getByRole("textbox", { name: m.equipment_camera() })).not.toHaveAttribute("aria-invalid", "true")
    },
    TEST_MS,
  )

  it(
    "narrows Locations to the locations that need attention from the status bar's link, with Show all",
    async () => {
      serve(catalog({ locations: [location("loc-1", "Lights", "captures"), location("loc-2", "NAS", "captures", { availability: "offline" })] }))
      const { user, history } = renderAt("/settings/locations?issues=with-issues")
      expect(await screen.findByRole("rowheader", { name: "NAS" })).toBeInTheDocument()
      expect(screen.queryByRole("rowheader", { name: "Lights" })).toBeNull()
      expect(screen.getByText(m.settings_locations_with_issues())).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.plan_show_all() }))
      expect(await screen.findByRole("rowheader", { name: "Lights" })).toBeInTheDocument()
      expect(history.location.search).not.toContain("issues")
    },
    TEST_MS,
  )

  it(
    "keeps the user's edits when a save fails, and shows the saved value after a remount",
    async () => {
      const host = serve()
      const first = renderAt("/settings/matching")
      await first.user.click(await screen.findByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_label_matching() })
      const days = within(dialog).getByLabelText(label(m.equipment_matching_window_days(), m.calibration_unit_days()))
      await first.user.clear(days)
      await first.user.type(days, "120")
      host.fail("workflow_settings_save", "persistence_failure")
      await first.user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // The dialog stays open with what the user typed.
      expect(within(dialog).getByLabelText(label(m.equipment_matching_window_days(), m.calibration_unit_days()))).toHaveValue(120)
      await first.user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.workflow.settings.darkBias.windowDays).toBe(120)

      cleanup()
      mockIPC(host.handler)
      renderAt("/settings/matching")
      // The thresholds table shows the saved value with its unit (CAL-FR-24).
      const saved = await screen.findAllByRole("row", { name: new RegExp(m.equipment_matching_window_days()) })
      expect(saved.map((row) => within(row).getAllByRole("cell").map((c) => c.textContent))).toEqual([["120", m.calibration_unit_days()], ["120", m.calibration_unit_days()]])
    },
    TEST_MS,
  )

  it(
    "shows which naming tokens the template preview left out (STO-IMP-FR-07)",
    async () => {
      serve()
      const { user } = renderAt("/settings/naming")
      const row = await screen.findByRole("row", { name: new RegExp(m.naming_type_lights()) })
      const buttons = within(row).getAllByRole("button")
      await user.click(buttons.at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_edit_title({ name: m.naming_type_lights() }) })
      expect(await within(dialog).findByText("M31")).toBeInTheDocument()
      // The preview names the token it left out beside the path.
      expect(dialog).toHaveTextContent(`${m.import_phase_excluded()}filter`)
    },
    TEST_MS,
  )

  it(
    "lists the nine naming tokens, each left out when it has no value (STO-IMP-FR-07)",
    async () => {
      serve()
      renderAt("/settings/naming")
      const table = await screen.findByRole("table", { name: m.fields_tokens() })
      const tokens = ["target", "filter", "date", "frame_type", "camera", "exposure", "gain", "binning", "set_temp"]
      expect(within(table).getAllByRole("rowheader").map((cell) => cell.textContent)).toEqual(tokens.map((t) => `{${t}}`))
      for (const token of tokens) expect(within(table).getByRole("row", { name: new RegExp(`\\{${token}\\}`) })).toHaveTextContent(m.fields_token_omitted())
    },
    TEST_MS,
  )

  it(
    "saves a template that names no folder for the sample, but not one with an unknown token (STO-IMP-FR-07)",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/naming")
      const row = await screen.findByRole("row", { name: new RegExp(m.naming_type_lights()) })
      await user.click(within(row).getAllByRole("button").at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_edit_title({ name: m.naming_type_lights() }) })
      const field = within(dialog).getByRole("textbox", { name: m.template_column_template() })
      const save = () => within(dialog).getByRole("button", { name: m.settings_save() })

      await user.clear(field)
      await user.type(field, "{{nope}")
      await waitFor(() => expect(save()).toHaveAttribute("aria-disabled", "true"))

      await user.clear(field)
      await user.type(field, "{{filter}")
      // The sample has no filter: no folder for it, the token named, and still savable.
      expect(await within(dialog).findByText(m.naming_sample_no_folder())).toBeInTheDocument()
      expect(dialog).toHaveTextContent(`${m.import_phase_excluded()}filter`)
      await waitFor(() => expect(save()).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(save())
      await waitFor(() => expect(host.sent("naming_save").map((args) => args.template)).toEqual(["{filter}"]))
    },
    TEST_MS,
  )

  it(
    "reads a stale revision again after the library refuses it, and the next save names the current one",
    async () => {
      const host = serve()
      const { user } = renderAt("/settings/naming")
      await user.click(await screen.findByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_label_group_keywords() })
      // Someone else saved the settings since the page read them.
      host.state.workflow = { ...host.state.workflow, revision: 9 }
      const group = within(dialog).getByRole("textbox", { name: m.naming_keyword_group() })
      await user.clear(group)
      await user.type(group, "SET")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("workflow_settings_save").map((args) => args.expectedRevision)).toEqual([5])
      await waitFor(() => expect(host.sent("workflow_settings_get").length).toBeGreaterThan(1))
      // The dialog keeps the user's text; the next save names the revision read again.
      expect(within(dialog).getByRole("textbox", { name: m.naming_keyword_group() })).toHaveValue("SET")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(host.sent("workflow_settings_save").map((args) => args.expectedRevision)).toEqual([5, 9]))
      expect(host.state.workflow.settings.keywords.group).toBe("SET")
    },
    TEST_MS,
  )

  it(
    "shows the native catalog directory on About",
    async () => {
      const host = serve()
      renderAt("/settings/about")
      expect(await screen.findByText(m.about_stored_in())).toBeInTheDocument()
      expect(await screen.findByText("/PlateVault/Data")).toBeInTheDocument()
      expect(host.sent("library_data_location")).toEqual([{}])
    },
    TEST_MS,
  )

  it(
    "saves Target lookup over its revision, shows it after a remount, and names the provider that answered the test",
    async () => {
      const resolved = {
        id: "t-ned",
        designation: "PVQ NED Galaxy",
        aliases: [],
        commonName: null,
        objectType: "galaxy",
        coordinates: { raDeg: 200.5, decDeg: -20.25, frame: "icrs" },
        provenance: { source: "provider" as const, name: "sesame", id: null },
        providerId: null,
      }
      const host = serve(catalog({ resolved }))
      const { user } = renderAt("/settings/targets")
      const page = await screen.findByRole("main")
      expect(await within(page).findByText(m.status_off())).toBeInTheDocument()
      expect(within(page).getByText(m.targets_source_sesame())).toBeInTheDocument()

      // Off: Test sends nothing.
      await user.type(within(page).getByRole("textbox", { name: m.settings_lookup_query() }), "PVQ NED Galaxy")
      await user.click(within(page).getByRole("button", { name: m.settings_lookup_test() }))
      expect(await within(page).findByText(m.settings_lookup_off())).toBeInTheDocument()
      expect(host.sent("library_resolve_target")).toEqual([])

      await user.click(within(page).getByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      await user.click(within(dialog).getByRole("switch", { name: m.settings_lookup_online() }))
      await user.click(within(dialog).getByRole("button", { name: m.targets_source_simbad() }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("lookup_provider_save")).toEqual([{ settings: { online: true, provider: "simbad" }, expectedRevision: 0 }])
      expect(host.state.lookup).toEqual({ settings: { online: true, provider: "simbad" }, revision: 1 })

      cleanup()
      renderAt("/settings/targets")
      const reloaded = await screen.findByRole("main")
      expect(await within(reloaded).findByText(m.status_on())).toBeInTheDocument()
      expect(within(reloaded).getByText(m.targets_source_simbad())).toBeInTheDocument()

      await user.type(within(reloaded).getByRole("textbox", { name: m.settings_lookup_query() }), "PVQ NED Galaxy")
      await user.click(within(reloaded).getByRole("button", { name: m.settings_lookup_test() }))
      // The saved choice is SIMBAD, but Sesame answered (another writer switched): the heading names Sesame.
      expect(await within(reloaded).findByText(m.settings_lookup_resolved({ provider: m.targets_source_sesame() }))).toBeInTheDocument()
      expect(host.sent("library_resolve_target")).toEqual([{ query: "PVQ NED Galaxy" }])
    },
    TEST_MS,
  )

  it(
    "names no provider when a Test misses after another writer switched, and does not call an ambiguous name a timeout",
    async () => {
      const host = serve(catalog({ lookup: { settings: { online: true, provider: "simbad" }, revision: 0 } }))
      const { user } = renderAt("/settings/targets")
      const page = await screen.findByRole("main")
      expect(await within(page).findByText(m.targets_source_simbad())).toBeInTheDocument()
      // Someone else switched to Sesame since the page read SIMBAD; Sesame knows no such object.
      host.state.lookup = { settings: { online: true, provider: "sesame" }, revision: 1 }
      await user.type(within(page).getByRole("textbox", { name: m.settings_lookup_query() }), "PVQ Unknown")
      await user.click(within(page).getByRole("button", { name: m.settings_lookup_test() }))
      const miss = await within(page).findByText(m.settings_lookup_not_found({ query: "PVQ Unknown" }))
      expect(miss.textContent).not.toContain(m.targets_source_simbad())
      expect(miss.textContent).not.toContain(m.targets_source_sesame())

      // Several objects match: the provider answered, so the notice is not "didn't answer".
      host.state.resolveRefusal = "invalid_input"
      await user.click(within(page).getByRole("button", { name: m.settings_lookup_test() }))
      expect(await within(page).findByText(m.settings_lookup_ambiguous({ query: "PVQ Unknown" }))).toBeInTheDocument()
      expect(within(page).queryByText(m.settings_lookup_failed())).toBeNull()
      expect(host.sent("library_resolve_target")).toEqual([{ query: "PVQ Unknown" }, { query: "PVQ Unknown" }])
    },
    TEST_MS,
  )

  it(
    "calls a punctuation-only Test name invalid, not ambiguous, and sends nothing",
    async () => {
      const host = serve(catalog({ lookup: { settings: { online: true, provider: "sesame" }, revision: 1 } }))
      host.state.resolveRefusal = "invalid_input"
      const { user } = renderAt("/settings/targets")
      const page = await screen.findByRole("main")
      await user.type(await within(page).findByRole("textbox", { name: m.settings_lookup_query() }), "?!")
      await user.click(within(page).getByRole("button", { name: m.settings_lookup_test() }))
      expect(await within(page).findByText(m.settings_lookup_invalid_name({ query: "?!" }))).toBeInTheDocument()
      expect(within(page).queryByText(m.settings_lookup_ambiguous({ query: "?!" }))).toBeNull()
      expect(host.sent("library_resolve_target")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "keeps another writer's offline choice when a stale provider edit is saved again",
    async () => {
      const host = serve(catalog({ lookup: { settings: { online: true, provider: "sesame" }, revision: 0 } }))
      const { user } = renderAt("/settings/targets")
      const page = await screen.findByRole("main")
      expect(await within(page).findByText(m.status_on())).toBeInTheDocument()
      await user.click(within(page).getByRole("button", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      await user.click(within(dialog).getByRole("button", { name: m.targets_source_simbad() }))
      // Someone else turned online lookup off since the page read it.
      host.state.lookup = { settings: { online: false, provider: "sesame" }, revision: 1 }
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // The fresh read shows the other writer's choice; the user's own edit stays.
      await waitFor(() => expect(within(dialog).getByRole("switch", { name: m.settings_lookup_online() })).not.toBeChecked())
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("lookup_provider_save")).toEqual([
        { settings: { online: true, provider: "simbad" }, expectedRevision: 0 },
        { settings: { online: false, provider: "simbad" }, expectedRevision: 1 },
      ])
      expect(host.state.lookup).toEqual({ settings: { online: false, provider: "simbad" }, revision: 2 })
    },
    TEST_MS,
  )
})

describe.each(LOCALES)("First-run setup in %s", (locale) => {
  beforeEach(() => {
    act(() => setLocale(locale))
  })

  it(
    "keeps Start scan unavailable until a Captures location is registered, with the criteria set",
    async () => {
      serve(catalog({ criteria: { criteria: CRITERIA, revision: 2 } }))
      renderAt("/setup")
      const proceed = await screen.findByRole("button", { name: m.setup_start_scan() })
      expect(proceed).toBeDisabled()
      cleanup()
      serve(catalog({ locations: [location("loc-1", "Lights", "captures")], criteria: { criteria: CRITERIA, revision: 2 } }))
      renderAt("/setup")
      await screen.findByRole("rowheader", { name: "Lights" })
      await waitFor(() => expect(screen.getByRole("button", { name: m.setup_start_scan() })).not.toBeDisabled())
    },
    TEST_MS,
  )

  it(
    "keeps Start scan disabled with a short hover note while no Captures location exists (J19 S1)",
    async () => {
      serve()
      renderAt("/setup")
      const start = await screen.findByRole("button", { name: m.setup_start_scan() })
      expect(start).toBeDisabled()
      expect(start).toHaveAccessibleDescription(expect.stringContaining(m.setup_captures_needed()))
    },
    TEST_MS,
  )

  it(
    "is one page in the order language, locations, Scan, with no step header and no does or never-does list (D-W172, J19 S1)",
    async () => {
      serve(catalog({ setup: "not_started", locations: [location("loc-1", "Lights", "captures")] }))
      const { user } = renderAt("/setup")
      expect(await screen.findByRole("button", { name: m.setup_start_scan() })).toBeInTheDocument()
      expect(screen.queryByRole("navigation")).toBeNull()
      expect(document.querySelector("[data-step-strip]")).toBeNull()
      for (const gone of ["What PlateVault does", "What it never does", "O que o PlateVault faz", "O que ele nunca faz", m.locale_machine_generated()]) {
        expect(screen.queryByText(gone, { exact: false })).toBeNull()
      }
      expect(screen.queryByRole("heading", { name: /^(Index|Indexar)$/ })).toBeNull()
      // The column, the status text and the row action read Scan, not Index (the owner's rename).
      expect((await screen.findAllByRole("columnheader", { name: m.location_col_indexed() })).length).toBeGreaterThan(0)
      expect(screen.getByText(m.location_not_indexed_yet())).toBeInTheDocument()
      const row = screen.getByRole("rowheader", { name: /Lights/ }).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: new RegExp("Lights") }))
      expect(await screen.findByRole("menuitem", { name: named(m.location_index_now()) })).toBeInTheDocument()
      for (const text of [m.location_col_indexed(), m.location_not_indexed_yet(), m.location_index_now()]) {
        expect(text).toMatch(locale === "pt-BR" ? /scane/i : /scan/i)
        expect(text).not.toMatch(/index/i)
      }
      const language = screen.getByRole("combobox", { name: m.shell_language() })
      const captures = screen.getByRole("heading", { name: roleTitle(m, "captures").title })
      const scan = screen.getByRole("heading", { level: 2, name: m.setup_scan_title() })
      expect(language.compareDocumentPosition(captures) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
      expect(captures.compareDocumentPosition(scan) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    },
    TEST_MS,
  )

  it(
    "redirects /setup/locations and /setup/index to /setup",
    async () => {
      for (const path of ["/setup/locations", "/setup/index"]) {
        serve(catalog({ setup: "not_started" }))
        const { history } = renderAt(path)
        await waitFor(() => expect(history.location.pathname).toBe("/setup"))
        expect(await screen.findByRole("button", { name: m.setup_start_scan() })).toBeInTheDocument()
        cleanup()
      }
    },
    TEST_MS,
  )

  it(
    "turns single-key shortcuts off in Appearance, and Restore defaults turns them on again (LIB-AC-45)",
    async () => {
      serve()
      // The preference lives outside the library, so a run in the other locale must not leak into this one.
      act(() => setSingleKeyShortcuts(true))
      const { user } = renderAt("/settings/appearance")
      const toggle = await screen.findByRole("switch", { name: m.shortcuts_single_key() })
      expect(toggle).toBeChecked()
      await user.click(toggle)
      await waitFor(() => expect(toggle).not.toBeChecked())
      await user.click(screen.getByRole("button", { name: named(m.settings_restore_defaults()) }))
      const confirm = await screen.findByRole("alertdialog")
      await user.click(within(confirm).getByRole("button", { name: m.settings_restore_defaults() }))
      await waitFor(() => expect(screen.getByRole("switch", { name: m.shortcuts_single_key() })).toBeChecked())
    },
    TEST_MS,
  )

  it(
    "shows the Developer Mode row in Settings › Applications on Windows only (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const results = location("loc-2", "Results", "results")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), results] }))
      const { user } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByText(m.status_not_checked())).toBeInTheDocument()
      expect(host.sent("library_check_symlinks")).toEqual([])
      await user.click(within(row).getByRole("button", { name: m.settings_developer_mode_check() }))
      expect(await within(row).findByText(m.targets_permission_denied())).toBeInTheDocument()
      expect(host.sent("library_check_symlinks")).toEqual([{ folder: results.location.path }])
      await user.click(within(row).getByRole("button", { name: m.settings_open_windows_settings() }))
      expect(host.sent("library_open_developer_settings")).toEqual([{}])
      // Check again rereads the setting only; the folder probe runs again only through Check now.
      await user.click(within(row).getByRole("button", { name: m.apps_check_again() }))
      await waitFor(() => expect(host.sent("library_developer_mode")).toHaveLength(2))
      expect(host.sent("library_check_symlinks")).toHaveLength(1)
      await user.click(within(row).getByRole("button", { name: m.settings_developer_mode_check() }))
      await waitFor(() => expect(host.sent("library_check_symlinks")).toHaveLength(2))
      cleanup()
      vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel")
      const mac = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      renderAt("/settings/applications")
      await screen.findByRole("heading", { level: 2, name: m.settings_applications() })
      expect(screen.queryByRole("heading", { name: m.settings_developer_mode() })).toBeNull()
      expect(mac.sent("library_check_symlinks")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "reads the Developer Mode status on open without any folder check, and Check now stays a separate probe (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const results = location("loc-2", "Results", "results")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), results] }))
      host.state.developerMode = true
      const { user } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByText(m.status_on())).toBeInTheDocument()
      expect(within(row).queryByText(m.status_unknown())).toBeNull()
      expect(host.sent("library_developer_mode")).toHaveLength(1)
      expect(host.sent("library_check_symlinks")).toEqual([])
      await user.click(within(row).getByRole("button", { name: m.settings_developer_mode_check() }))
      await waitFor(() => expect(host.sent("library_check_symlinks")).toEqual([{ folder: results.location.path }]))
    },
    TEST_MS,
  )

  it(
    "offers Open Windows settings when the status read says Off, and reads Unknown when it cannot be read (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      host.state.developerMode = false
      renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByText(m.status_off())).toBeInTheDocument()
      expect(within(row).getByRole("button", { name: m.settings_open_windows_settings() })).toBeInTheDocument()
      expect(host.sent("library_check_symlinks")).toEqual([])
      cleanup()
      const unknown = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      renderAt("/settings/applications")
      const blank = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(blank).findByText(m.status_unknown())).toBeInTheDocument()
      await waitFor(() => expect(unknown.sent("library_developer_mode")).toHaveLength(1))
    },
    TEST_MS,
  )

  it(
    "Check again rereads Developer Mode: Off, the switch turns on, Check again reads On, with no folder probe (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      // No folder registered: Check again must still reread the setting.
      const host = serve(catalog({ locations: [] }))
      host.state.developerMode = false
      const { user } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByText(m.status_off())).toBeInTheDocument()
      expect(within(row).queryByRole("button", { name: m.settings_developer_mode_check() })).toBeNull()
      await user.click(within(row).getByRole("button", { name: m.settings_open_windows_settings() }))
      expect(host.sent("library_open_developer_settings")).toEqual([{}])
      // Open Windows settings alone does not change the row.
      expect(within(row).getByText(m.status_off())).toBeInTheDocument()
      host.state.developerMode = true
      await user.click(within(row).getByRole("button", { name: m.apps_check_again() }))
      expect(await within(row).findByText(m.status_on())).toBeInTheDocument()
      expect(within(row).queryByText(m.status_off())).toBeNull()
      expect(host.sent("library_developer_mode")).toHaveLength(2)
      expect(host.sent("library_check_symlinks")).toEqual([])
      cleanup()
      // With a folder registered, Check again still reads the setting and never probes the folder.
      const withFolder = serve(catalog({ locations: [location("loc-2", "Results", "results")] }))
      withFolder.state.developerMode = false
      const second = renderAt("/settings/applications")
      const again = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(again).findByText(m.status_off())).toBeInTheDocument()
      withFolder.state.developerMode = true
      await second.user.click(within(again).getByRole("button", { name: m.apps_check_again() }))
      expect(await within(again).findByText(m.status_on())).toBeInTheDocument()
      expect(within(again).getByText(m.status_not_checked())).toBeInTheDocument()
      expect(withFolder.sent("library_check_symlinks")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "keeps a registry Off visible when Check now finds links work, and labels that result as link capability (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const results = location("loc-2", "Results", "results")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), results] }))
      host.state.developerMode = false
      host.state.symlinks = "available"
      const { user } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByText(m.status_off())).toBeInTheDocument()
      await user.click(within(row).getByRole("button", { name: m.settings_developer_mode_check() }))
      // The probe proves only that a link can be made in Results; it never turns the registry Off into On.
      expect(await within(row).findByText(m.location_symlinks_supported())).toBeInTheDocument()
      expect(within(row).getByText(m.settings_developer_mode_setting())).toBeInTheDocument()
      expect(within(row).getByText(m.settings_symlinks_in({ name: "Results" }))).toBeInTheDocument()
      expect(within(row).getByText(m.status_off())).toBeInTheDocument()
      expect(within(row).queryByText(m.status_on())).toBeNull()
      expect(within(row).getByRole("button", { name: m.settings_open_windows_settings() })).toBeInTheDocument()
      expect(host.sent("library_check_symlinks")).toEqual([{ folder: results.location.path }])
    },
    TEST_MS,
  )

  it(
    "opening Settings on Windows runs no symlink check, which writes a test file (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), location("loc-2", "Results", "results")] }))
      renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
      await new Promise((resolve) => setTimeout(resolve, 50))
      expect(host.sent("library_check_symlinks")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "keeps the Developer Mode row when a scan-history read fails, and shows a locations failure with Check again (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      host.fail("library_list_operations", "persistence_failure")
      renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
      cleanup()
      const broken = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      let failing = true
      mockIPC((command, args) => {
        if (failing && command === "library_list_locations") broken.fail(command, "persistence_failure")
        return broken.handler(command, args)
      })
      const { user } = renderAt("/settings/applications")
      // The row is replaced by the failure view, so look it up again rather than hold the old node.
      const again = await screen.findByRole("button", { name: m.apps_check_again() })
      failing = false
      await user.click(again)
      const healed = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(healed).findByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "runs the writing symlink check once, on click, and not again when a saved profile refreshes the library reads (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), location("loc-2", "Results", "results")] }))
      const { user, client } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      await user.click(await within(row).findByRole("button", { name: m.settings_developer_mode_check() }))
      expect(await within(row).findByText(m.targets_permission_denied())).toBeInTheDocument()
      const reads = host.sent("library_list_locations").length
      // What a saved profile does: every library read is refreshed.
      await act(() => client.invalidateQueries())
      await waitFor(() => expect(host.sent("library_list_locations").length).toBeGreaterThan(reads))
      await new Promise((resolve) => setTimeout(resolve, 50))
      expect(host.sent("library_check_symlinks")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "shows Not checked and Check now when the target folder changes after a check, and runs no second check (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      const { user, client } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      await user.click(await within(row).findByRole("button", { name: m.settings_developer_mode_check() }))
      expect(await within(row).findByText(m.targets_permission_denied())).toBeInTheDocument()
      host.state.locations = [...host.state.locations, location("loc-2", "Results", "results")]
      await act(() => client.invalidateQueries())
      const next = (await screen.findByText(m.settings_symlinks_in({ name: "Results" }))).closest("section") as HTMLElement
      expect(within(next).getByText(m.status_not_checked())).toBeInTheDocument()
      expect(within(next).queryByText(m.targets_permission_denied())).toBeNull()
      expect(within(next).getByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
      // The Captures result must not drive actions for the unchecked Results folder.
      expect(within(next).queryByRole("button", { name: m.settings_open_windows_settings() })).toBeNull()
      host.state.locations = host.state.locations.filter((l) => l.location.role !== "results")
      await act(() => client.invalidateQueries())
      const back = (await screen.findByText(m.settings_symlinks_in({ name: "Lights" }))).closest("section") as HTMLElement
      expect(within(back).getByRole("button", { name: m.settings_open_windows_settings() })).toBeInTheDocument()
      await new Promise((resolve) => setTimeout(resolve, 50))
      expect(host.sent("library_check_symlinks")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "shows a failed locations refresh with Check again over the cached Developer Mode row, then recovers (J18 S7a)",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
      let failing = false
      mockIPC((command, args) => {
        if (failing && command === "library_list_locations") host.fail(command, "persistence_failure")
        return host.handler(command, args)
      })
      const { user, client } = renderAt("/settings/applications")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(row).findByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
      failing = true
      await act(() => client.invalidateQueries())
      // The row is replaced by the failure view, so look it up again rather than hold the old node;
      // wait for the swap first, since the row's own Check again (the setting's reread) shares the label.
      await waitFor(() => expect(screen.queryByRole("button", { name: m.settings_developer_mode_check() })).toBeNull())
      const again = await screen.findByRole("button", { name: m.apps_check_again() })
      failing = false
      await user.click(again)
      const healed = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(await within(healed).findByRole("button", { name: m.settings_developer_mode_check() })).toBeInTheDocument()
      // The failure view is gone: the healed row names its folder, and its one Check again is the setting's own.
      expect(within(healed).getByText(m.settings_symlinks_in({ name: "Lights" }))).toBeInTheDocument()
      expect(within(healed).getAllByRole("button", { name: m.apps_check_again() })).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "adds a Captures location from the native picker in setup, and Cancel adds nothing",
    async () => {
      const host = serve(catalog({ criteria: { criteria: CRITERIA, revision: 2 } }))
      const { user } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: named(m.location_role_captures_add()) }))
      const dialog = await screen.findByRole("dialog")
      await user.click(within(dialog).getByRole("button", { name: m.import_choose_a_folder() }))
      await waitFor(() => expect(host.sent("library_pick_folder")).toHaveLength(1))
      expect(within(dialog).getByRole("button", { name: m.storage_add_location() })).toHaveAttribute("aria-disabled", "true")
      host.state.picked = nativePath("/Volumes/Astro/Lights")
      await user.click(within(dialog).getByRole("button", { name: m.import_choose_a_folder() }))
      expect(await within(dialog).findByText("/Volumes/Astro/Lights")).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.storage_add_location() }))
      await waitFor(() => expect(host.sent("library_register_location")).toEqual([{ path: nativePath("/Volumes/Astro/Lights"), displayName: "Lights", role: "captures" }]))
      await waitFor(() => expect(screen.getByRole("button", { name: m.setup_start_scan() })).not.toBeDisabled())
    },
    TEST_MS,
  )

  it(
    "shows no Developer Mode row on macOS or Linux",
    async () => {
      for (const platform of ["MacIntel", "Linux x86_64"]) {
        vi.spyOn(navigator, "platform", "get").mockReturnValue(platform)
        const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
        renderAt("/setup")
        await screen.findByRole("rowheader", { name: "Lights" })
        expect(screen.queryByRole("heading", { name: m.settings_developer_mode() })).toBeNull()
        expect(host.sent("library_check_symlinks")).toEqual([])
        cleanup()
      }
    },
    TEST_MS,
  )

  it(
    "on Windows opens Developer Mode settings when the check reads Off",
    async () => {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32")
      const results = location("loc-2", "Results", "results")
      const host = serve(catalog({ locations: [location("loc-1", "Lights", "captures"), results] }))
      const { user } = renderAt("/setup")
      const row = (await screen.findByRole("heading", { name: m.settings_developer_mode() })).closest("section") as HTMLElement
      expect(host.sent("library_check_symlinks")).toEqual([])
      await user.click(await within(row).findByRole("button", { name: m.settings_developer_mode_check() }))
      expect(await within(row).findByText(m.targets_permission_denied())).toBeInTheDocument()
      expect(host.sent("library_check_symlinks")).toEqual([{ folder: results.location.path }])
      const open = within(row).getByRole("button", { name: m.settings_open_windows_settings() })
      expect(open).not.toHaveAttribute("aria-disabled", "true")
      await user.click(open)
      expect(host.sent("library_open_developer_settings")).toEqual([{}])
      expect(await within(row).findByText(m.targets_permission_denied())).toBeInTheDocument()
      expect(host.sent("library_pick_folder")).toEqual([])
      // Check again rereads the setting and probes no folder; Check now probes it again.
      await user.click(within(row).getByRole("button", { name: m.apps_check_again() }))
      await waitFor(() => expect(host.sent("library_developer_mode")).toHaveLength(2))
      expect(host.sent("library_check_symlinks")).toHaveLength(1)
      await user.click(within(row).getByRole("button", { name: m.settings_developer_mode_check() }))
      await waitFor(() => expect(host.sent("library_check_symlinks")).toHaveLength(2))
    },
    TEST_MS,
  )

  it(
    "asks for Home's criteria with no value filled in, then saves them, scans and finishes setup on Open library",
    async () => {
      const host = serve(catalog({ setup: "not_started", locations: [location("loc-1", "Lights", "captures"), location("loc-2", "Darks", "calibration")] }))
      const { user, history } = renderAt("/setup")
      const start = await screen.findByRole("button", { name: m.setup_start_scan() })
      const criteria = (await screen.findByRole("heading", { level: 2, name: m.setup_scan_title() })).closest("section") as HTMLElement
      const altitude = within(criteria).getByLabelText(label(m.criteria_min_altitude(), m.criteria_unit_degrees()))
      expect(altitude).toHaveValue(null)

      await user.type(altitude, "30")
      await choose(user, criteria, m.criteria_darkness(), m.criteria_darkness_astronomical())
      await user.type(within(criteria).getByLabelText(label(m.criteria_min_duration(), m.criteria_unit_minutes())), "60")
      expect(start).not.toBeDisabled()
      await user.click(start)

      await waitFor(() => expect(host.sent("library_start_scan")).toEqual([{ locationId: "loc-1" }, { locationId: "loc-2" }]))
      expect(host.sent("planning_save_home_criteria")).toEqual([{ criteria: { ...CRITERIA, moon: { kind: "none" } }, expectedRevision: 0 }])
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await waitFor(() => expect(history.location.pathname).toBe("/"))
      expect(host.sent("library_leave_setup")).toEqual([{ exit: "finish" }])
      expect(host.state.setup).toBe("finished")
    },
    TEST_MS,
  )

  it(
    "marks every missing criterion invalid on Start scan, with no message, focuses the first and starts no scan (astro_plan-iwp5e)",
    async () => {
      const host = serve(catalog({ setup: "not_started", locations: [location("loc-1", "Lights", "captures")] }))
      const { user } = renderAt("/setup")
      const start = await screen.findByRole("button", { name: m.setup_start_scan() })
      const criteria = (await screen.findByRole("heading", { level: 2, name: m.setup_scan_title() })).closest("section") as HTMLElement
      const altitude = within(criteria).getByLabelText(label(m.criteria_min_altitude(), m.criteria_unit_degrees()))
      expect(start).not.toBeDisabled()
      expect(screen.queryByText(m.actions_blocked({ action: m.setup_start_scan() }))).toBeNull()
      await user.click(start)

      const duration = within(criteria).getByLabelText(label(m.criteria_min_duration(), m.criteria_unit_minutes()))
      await waitFor(() => expect(altitude).toHaveAttribute("aria-invalid", "true"))
      expect(duration).toHaveAttribute("aria-invalid", "true")
      expect(within(criteria).getAllByRole("combobox").every((c) => c.getAttribute("aria-invalid") === "true")).toBe(true)
      expect(altitude).toHaveFocus()
      expect(within(criteria).queryByText(m.criteria_error_altitude())).toBeNull()
      expect(within(criteria).queryByText(m.criteria_error_choose())).toBeNull()
      expect(host.sent("library_start_scan")).toEqual([])
      expect(host.sent("planning_save_home_criteria")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "marks and focuses only the one invalid criterion on Start scan and starts no scan (astro_plan-iwp5e)",
    async () => {
      const host = serve(catalog({ setup: "not_started", locations: [location("loc-1", "Lights", "captures")] }))
      const { user } = renderAt("/setup")
      const start = await screen.findByRole("button", { name: m.setup_start_scan() })
      const criteria = (await screen.findByRole("heading", { level: 2, name: m.setup_scan_title() })).closest("section") as HTMLElement
      const altitude = within(criteria).getByLabelText(label(m.criteria_min_altitude(), m.criteria_unit_degrees()))
      const duration = within(criteria).getByLabelText(label(m.criteria_min_duration(), m.criteria_unit_minutes()))
      await user.type(altitude, "30")
      await choose(user, criteria, m.criteria_darkness(), m.criteria_darkness_astronomical())
      await user.type(duration, "5000")
      await user.click(start)

      await waitFor(() => expect(duration).toHaveFocus())
      expect(duration).toHaveAttribute("aria-invalid", "true")
      expect(altitude).not.toHaveAttribute("aria-invalid")
      expect(within(criteria).getAllByRole("combobox").some((c) => c.getAttribute("aria-invalid") === "true")).toBe(false)
      expect(within(criteria).queryByText(m.criteria_error_duration())).toBeNull()
      expect(host.sent("library_start_scan")).toEqual([])
      expect(host.sent("planning_save_home_criteria")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "keeps Start scan unavailable without a Captures location, even with the criteria set",
    async () => {
      serve(catalog({ locations: [location("loc-1", "Darks", "calibration")], criteria: { criteria: CRITERIA, revision: 2 } }))
      renderAt("/setup")
      const start = await screen.findByRole("button", { name: m.setup_start_scan() })
      await screen.findByRole("rowheader", { name: "Darks" })
      expect(start).toBeDisabled()
    },
    TEST_MS,
  )

  /** A library whose setup is done but for the exit: a Captures location, scanned, and stored criteria, so Open library shows. */
  const finishable = (setup: "not_started" | "finished" = "not_started") =>
    catalog({ setup, locations: [location("loc-1", "Lights", "captures")], scans: [scan("scan-0", "loc-1")], criteria: { criteria: CRITERIA, revision: 2 } })

  it(
    "offers no Set up later exit and no explanation of the Captures rule (owner ruling 2026-12-10)",
    async () => {
      serve(catalog({ setup: "not_started" }))
      renderAt("/setup")
      const start = await screen.findByRole("button", { name: m.setup_start_scan() })
      expect(start).toBeDisabled()
      expect(start).toHaveAccessibleDescription(new RegExp(m.setup_captures_needed()))
      for (const gone of ["Set up later", "Configurar mais tarde", "Add a capture location to start the scan", "Adicione um local de capturas para iniciar a varredura", "only required role", "única função obrigatória"]) {
        expect(screen.queryByRole("button", { name: new RegExp(gone, "i") })).toBeNull()
        expect(screen.queryByText(gone, { exact: false })).toBeNull()
      }
    },
    TEST_MS,
  )

  it(
    "records Open library as finished and opens the walk on the first exit from setup",
    async () => {
      const host = serve(finishable())
      const { user, history } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await waitFor(() => expect(history.location.pathname).toBe("/"))
      expect(host.sent("library_leave_setup")).toEqual([{ exit: "finish" }])
      expect(host.state.setup).toBe("finished")
      expect(walkIsOpen()).toBe(true)
    },
    TEST_MS,
  )

  it(
    "marks and focuses a bad duration on Open library, keeps setup open and saves nothing (astro_plan-iwp5e)",
    async () => {
      const host = serve(finishable())
      const { user, history } = renderAt("/setup")
      const criteria = (await screen.findByRole("heading", { level: 2, name: m.setup_scan_title() })).closest("section") as HTMLElement
      const duration = await within(criteria).findByLabelText(label(m.criteria_min_duration(), m.criteria_unit_minutes()))
      await user.clear(duration)
      await user.type(duration, "5000")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))

      await waitFor(() => expect(duration).toHaveFocus())
      expect(duration).toHaveAttribute("aria-invalid", "true")
      expect(within(criteria).queryByText(m.criteria_error_duration())).toBeNull()
      expect(history.location.pathname).toBe("/setup")
      expect(host.sent("library_leave_setup")).toEqual([])
      expect(host.sent("planning_save_home_criteria")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "opens no walk when a library that already left setup leaves it again",
    async () => {
      const host = serve(finishable("finished"))
      const { user, history } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await waitFor(() => expect(history.location.pathname).toBe("/"))
      expect(host.sent("library_leave_setup")).toEqual([{ exit: "finish" }])
      expect(host.state.setup).toBe("finished")
      expect(walkIsOpen()).toBe(false)
    },
    TEST_MS,
  )

  it(
    "opens no walk when another window left setup after this one read it, trusting the write over the read",
    async () => {
      const host = serve(finishable())
      const { user, history } = renderAt("/setup")
      // Every read says not_started; another window leaves first, so this write is not the first exit.
      host.exitElsewhere()
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await waitFor(() => expect(history.location.pathname).toBe("/"))
      expect(host.sent("library_leave_setup")).toEqual([{ exit: "finish" }])
      expect(host.state.setup).toBe("finished")
      expect(walkIsOpen()).toBe(false)
    },
    TEST_MS,
  )

  it(
    "keeps the user in setup when the library refuses to record the exit",
    async () => {
      const host = serve(finishable())
      host.fail("library_leave_setup", "persistence_failure")
      const { user, history } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await waitFor(() => expect(host.sent("library_leave_setup")).toHaveLength(1))
      expect(history.location.pathname).toBe("/setup")
      expect(host.state.setup).toBe("not_started")
      expect(walkIsOpen()).toBe(false)
    },
    TEST_MS,
  )

  /** Give the shell's nav rows and toolbar a box, so the walk finds its anchors in jsdom. */
  function layOutAnchors() {
    const real = Element.prototype.getBoundingClientRect
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return this.matches("[data-nav-item], [data-action]") ? new DOMRect(10, 10, 80, 20) : real.call(this)
    })
  }

  it(
    "starts the walk after the first setup exit, with Skip and Close on its first stop (owner ruling 2026-12-10)",
    async () => {
      layOutAnchors()
      serve(finishable())
      const { user } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      const card = await screen.findByRole("dialog", { name: walkStops(m, () => true, () => {})[0]?.title }, { timeout: 5000 })
      expect(within(card).getByRole("button", { name: m.walk_skip() })).toBeEnabled()
      expect(within(card).getByRole("button", { name: m.verb_close() })).toBeEnabled()
    },
    TEST_MS,
  )

  it(
    "ends the walk for good on Skip: a remount and the next library's first exit do not reopen it",
    async () => {
      layOutAnchors()
      serve(finishable())
      const { user } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      const card = await screen.findByRole("dialog", {}, { timeout: 5000 })
      await user.click(within(card).getByRole("button", { name: m.walk_skip() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      expect(walkIsOpen()).toBe(false)

      // A remount (a reload) with another library still at its first setup exit.
      cleanup()
      clearMocks()
      serve(finishable())
      const again = renderAt("/setup")
      await again.user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await waitFor(() => expect(again.history.location.pathname).toBe("/"))
      expect(walkIsOpen()).toBe(false)
      expect(screen.queryByRole("dialog")).toBeNull()
    },
    TEST_MS,
  )

  it(
    "still replays the walk from Settings › Help after it was skipped",
    async () => {
      layOutAnchors()
      serve(finishable())
      const { user } = renderAt("/setup")
      await user.click(await screen.findByRole("button", { name: m.setup_open_library() }))
      await user.click(within(await screen.findByRole("dialog", {}, { timeout: 5000 })).getByRole("button", { name: m.walk_skip() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      act(openWalk)
      expect(await screen.findByRole("dialog", {}, { timeout: 5000 })).toBeInTheDocument()
    },
    TEST_MS,
  )
})

describe("Settings › Goal templates editor (PRJ-FR-03, D-W90)", () => {
  const OSC: GoalTemplate = { id: "builtin:osc", name: "OSC broadband", builtin: true, revision: 1, goals: [{ kind: "integration", channel: null, goalSeconds: 36_000, qualityBars: [{ criterion: "usable_only" }] }] }
  const TWO_HA: GoalTemplate = {
    id: "tpl-ha",
    name: "Ha twice",
    builtin: false,
    revision: 1,
    goals: [
      { kind: "integration", channel: "Ha", goalSeconds: 7200, qualityBars: [{ criterion: "usable_only" }] },
      { kind: "frame_count", channel: "Ha", goalFrames: 40 },
    ],
  }

  async function duplicate(template: GoalTemplate) {
    serve(catalog({ templates: [OSC, TWO_HA] }))
    const { user } = renderAt("/settings/goal-templates")
    const row = (await screen.findByRole("rowheader", { name: template.name })).closest("tr") as HTMLElement
    await user.click(within(row).getByRole("button", { name: new RegExp(template.name) }))
    await user.click(await screen.findByRole("menuitem", { name: named(m.template_duplicate()) }))
    return screen.findByRole("dialog")
  }

  it(
    "duplicating the OSC template shows its OSC (broadband) goal with its FWHM field",
    async () => {
      const dialog = await duplicate(OSC)
      const row = within(dialog).getByRole("group", { name: m.goal_channel_goal({ channel: m.domain_template_osc_broadband_channel() }) })
      expect(within(row).getByRole("spinbutton", { name: m.goal_usable_hours() })).toHaveValue(10)
      expect(within(row).getByRole("spinbutton", { name: m.goal_fwhm_max() })).toBeInTheDocument()
      expect(within(dialog).queryByText(m.projects_no_goals())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "names each of two goals on one channel by its unit, and says Usable only for a Usable bar",
    async () => {
      const dialog = await duplicate(TWO_HA)
      const hours = within(dialog).getByRole("group", { name: m.goal_channel_goal({ channel: m.goal_channel_hours({ channel: "Ha" }) }) })
      const frames = within(dialog).getByRole("group", { name: m.goal_channel_goal({ channel: m.goal_channel_frames({ channel: "Ha" }) }) })
      expect(within(hours).getByRole("spinbutton", { name: m.goal_usable_hours() })).toHaveValue(2)
      expect(within(frames).getByRole("spinbutton", { name: m.goal_frames() })).toHaveValue(40)
      expect(within(hours).getByRole("button", { name: m.goal_remove_goal({ channel: m.goal_channel_hours({ channel: "Ha" }) }) })).toBeInTheDocument()
      expect(within(frames).getByRole("button", { name: m.goal_remove_goal({ channel: m.goal_channel_frames({ channel: "Ha" }) }) })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "lists the Usable bar, the FWHM limit and the OSC (broadband) label of each built-in goal",
    async () => {
      const LRGB: GoalTemplate = {
        id: "builtin:lrgb",
        name: "LRGB",
        builtin: true,
        revision: 1,
        goals: [
          { kind: "integration", channel: "L", goalSeconds: 21_600, qualityBars: [{ criterion: "usable_only" }, { criterion: "max_fwhm_median", maxArcsec: 3 }] },
          { kind: "integration", channel: "R", goalSeconds: 7200, qualityBars: [{ criterion: "usable_only" }] },
        ],
      }
      serve(catalog({ templates: [LRGB, OSC] }))
      renderAt("/settings/goal-templates")
      const row = (await screen.findByRole("rowheader", { name: "LRGB" })).closest("tr") as HTMLElement
      const usable = m.status_usable()
      expect(within(row).getByText(new RegExp(`L .*${usable} · ${m.domain_quality_max_fwhm({ arcsec: "3" })}.*R .*${usable}$`))).toBeInTheDocument()
      const osc = (await screen.findByRole("rowheader", { name: "OSC broadband" })).closest("tr") as HTMLElement
      const label = m.domain_template_osc_broadband_channel().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
      expect(within(osc).getByText(new RegExp(`^${label} .*${usable}$`))).toBeInTheDocument()
    },
    TEST_MS,
  )

  it("no locale keeps the retired shared-limit message", () => {
    for (const locale of LOCALES) expect(Object.keys(JSON.parse(readFileSync(`messages/${locale}.json`, "utf8")) as object)).not.toContain("goal_fwhm_shared")
  })
})

describe("orientation walk stops (LIB-FR-27)", () => {
  it("visits Projects, Targets, Sessions, Calibration, Import, Activity and Settings, and Home last", () => {
    const steps = walkStops(m, () => true, () => undefined)
    expect(steps.map((s) => s.id)).toEqual(["/projects", "/targets", "/sessions", "/calibration", "/import", "/activity", "/settings", "/"])
  })
  it("passes over a page that is not registered", () => {
    const steps = walkStops(m, (to) => to !== "/calibration", () => undefined)
    expect(steps.map((s) => s.id)).not.toContain("/calibration")
  })
})

describe("launch arguments", () => {
  it("round-trips arguments with spaces through one line", () => {
    const args = ["-r", "{view}", "My Script.js", "", 'say "hi"', "C:\\PixInsight\\bin", "a\\", "C:\\Program Files\\PixInsight\\"]
    expect(parseArgs(argsText(args))).toEqual(args)
  })
  it("writes an ordinary Windows path as typed, unquoted", () => {
    expect(argsText(["C:\\Tools\\run.exe", "{view}"])).toBe("C:\\Tools\\run.exe {view}")
  })
  it("keeps a typed Windows path's backslashes", () => {
    expect(parseArgs("C:\\Tools\\run.exe --input {view}")).toEqual(["C:\\Tools\\run.exe", "--input", "{view}"])
  })
})
