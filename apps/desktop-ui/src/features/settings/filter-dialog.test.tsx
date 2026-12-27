/**
 * Settings › Equipment, the filter dialog's passbands (spec 047 FR-010a to
 * FR-010d, x39a3.5): the Standard filter select, the Passbands table with
 * Custom rows, centre and width or min and max, the refusal that names the
 * field, the overlap warning that still saves, and the read-only passband
 * summary with no class label, in both locales.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000
const CLASS_LABEL = /narrowband|broadband|multiband|banda estreita|banda larga|multibanda/i

function serve() {
  const host = settingsHost(catalog())
  mockIPC(async (command, args) => host.handler(command, args))
  return host
}

function renderAt(url: string) {
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={createQueryClient()} />)
  return userEvent.setup()
}

type User = ReturnType<typeof userEvent.setup>

/** Add equipment › Filter, opened. */
async function addFilter(user: User) {
  await user.click(await screen.findByRole("button", { name: m.equipment_add_menu() }))
  await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.equipment_filter()}…?$`) }))
  return screen.findByRole("dialog")
}

async function choose(user: User, scope: HTMLElement, field: string, option: string) {
  await user.click(within(scope).getByRole("combobox", { name: field }))
  await user.click(await screen.findByRole("option", { name: option }))
}

const rowOf = (dialog: HTMLElement, n: number) => within(dialog).getByRole("group", { name: m.equipment_passband_row({ n }) })
const input = (scope: HTMLElement, label: string) => within(scope).getByRole("spinbutton", { name: label })

async function typeInto(user: User, field: HTMLElement, value: string) {
  await user.clear(field)
  await user.type(field, value)
}

/** A Custom first row: Add passband, then the Line select on Custom. */
async function addCustomRow(user: User, dialog: HTMLElement) {
  await user.click(within(dialog).getByRole("button", { name: m.equipment_passband_add() }))
  await choose(user, rowOf(dialog, 1), m.equipment_passband_line(), m.equipment_passband_custom())
}

const save = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: m.settings_save() })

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
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

describe("Settings › Equipment filter dialog", () => {
  it(
    "starts with Custom and no passband, and picking Duo-band fills the name and its two passbands",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      expect(within(dialog).getByRole("combobox", { name: m.equipment_standard_filter() })).toHaveTextContent(m.equipment_passband_custom())
      expect(within(dialog).queryByRole("group", { name: m.equipment_passband_row({ n: 1 }) })).toBeNull()
      await choose(user, dialog, m.equipment_standard_filter(), "Duo-band")
      expect(within(dialog).getByRole("textbox", { name: m.equipment_name() })).toHaveValue("Duo-band")
      expect(within(rowOf(dialog, 1)).getByRole("combobox", { name: m.equipment_passband_width() })).toHaveTextContent(m.equipment_passband_nm({ value: "15" }))
      expect(within(rowOf(dialog, 2)).getByRole("combobox", { name: m.equipment_passband_width() })).toHaveTextContent(m.equipment_passband_nm({ value: "35" }))
      expect(within(dialog).queryByRole("group", { name: m.equipment_passband_row({ n: 3 }) })).toBeNull()
      expect(within(dialog).getByRole("status")).toHaveTextContent("Ha 15 nm + OIII 35 nm")
      await user.click(save(dialog))
      await waitFor(() => expect(host.sent("library_save_filter")).toHaveLength(1))
      expect(host.sent("library_save_filter")[0]).toMatchObject({
        input: {
          name: "Duo-band",
          passbands: [
            { centreNm: 656.3, fwhmNm: 15 },
            { centreNm: 500.7, fwhmNm: 35 },
          ],
          bands: [],
        },
      })
    },
    TEST_MS,
  )

  it(
    "saves a custom ArIII row at 713.6 nm and 7 nm, summarised by its line name",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      await typeInto(user, within(dialog).getByRole("textbox", { name: m.equipment_name() }), "ArIII")
      await addCustomRow(user, dialog)
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_centre()), "713.6")
      await choose(user, rowOf(dialog, 1), m.equipment_passband_width(), m.equipment_passband_nm({ value: "7" }))
      expect(within(dialog).getByRole("status")).toHaveTextContent("ArIII 7 nm")
      await user.click(save(dialog))
      await waitFor(() => expect(host.sent("library_save_filter")).toHaveLength(1))
      expect(host.sent("library_save_filter")[0]).toMatchObject({ input: { name: "ArIII", passbands: [{ centreNm: 713.6, fwhmNm: 7 }], bands: [] } })
    },
    TEST_MS,
  )

  it(
    "min 640 and max 660 in Edges show centre 650 and width 20, and save as those",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      await typeInto(user, within(dialog).getByRole("textbox", { name: m.equipment_name() }), "Edges")
      await addCustomRow(user, dialog)
      await choose(user, rowOf(dialog, 1), m.equipment_passband_width(), m.equipment_passband_custom())
      await user.click(within(dialog).getByRole("switch", { name: m.equipment_passband_edges() }))
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_min()), "640")
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_max()), "660")
      expect(within(dialog).getByRole("status")).toHaveTextContent("650 nm (20 nm)")
      await user.click(within(dialog).getByRole("switch", { name: m.equipment_passband_edges() }))
      expect(input(rowOf(dialog, 1), m.equipment_passband_centre())).toHaveValue(650)
      expect(input(rowOf(dialog, 1), m.equipment_passband_width())).toHaveValue(20)
      await user.click(save(dialog))
      await waitFor(() => expect(host.sent("library_save_filter")).toHaveLength(1))
      expect(host.sent("library_save_filter")[0]).toMatchObject({ input: { passbands: [{ centreNm: 650, fwhmNm: 20 }] } })
    },
    TEST_MS,
  )

  it(
    "refuses centre 1200 naming the field, and min at or above max, and saves nothing",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      await typeInto(user, within(dialog).getByRole("textbox", { name: m.equipment_name() }), "Far")
      await addCustomRow(user, dialog)
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_centre()), "1200")
      const centre = input(rowOf(dialog, 1), m.equipment_passband_centre())
      expect(centre).toBeInvalid()
      const message = m.equipment_passband_error_row({ n: 1, error: m.equipment_passband_error_centre({ min: "300", max: "1,100" }) })
      expect(within(dialog).getByRole("group", { name: m.equipment_passbands() })).toHaveAccessibleDescription(message)
      await user.click(save(dialog))
      expect(host.sent("library_save_filter")).toEqual([])
      expect(within(dialog).getByRole("group", { name: m.equipment_passbands() })).toHaveFocus()

      await user.click(within(dialog).getByRole("switch", { name: m.equipment_passband_edges() }))
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_min()), "660")
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_max()), "640")
      expect(within(dialog).getByRole("group", { name: m.equipment_passbands() })).toHaveAccessibleDescription(m.equipment_passband_error_row({ n: 1, error: m.equipment_passband_error_edges() }))
      await user.click(save(dialog))
      expect(host.sent("library_save_filter")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "warns that overlapping passbands overlap and still saves them",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      await choose(user, dialog, m.equipment_standard_filter(), "Duo-band")
      expect(within(dialog).queryByText(m.equipment_passband_overlap({ a: 1, b: 3 }))).toBeNull()
      await user.click(within(dialog).getByRole("button", { name: m.equipment_passband_add() }))
      expect(within(dialog).getByText(m.equipment_passband_overlap({ a: 1, b: 3 }))).toBeVisible()
      // Editing a row leaves the standard filter, so the select reads Custom again.
      expect(within(dialog).getByRole("combobox", { name: m.equipment_standard_filter() })).toHaveTextContent(m.equipment_passband_custom())
      await user.click(save(dialog))
      await waitFor(() => expect(host.sent("library_save_filter")).toHaveLength(1))
      expect(host.sent("library_save_filter")[0]).toMatchObject({ input: { passbands: [{ centreNm: 656.3, fwhmNm: 15 }, { centreNm: 500.7, fwhmNm: 35 }, { centreNm: 656.3, fwhmNm: 7 }] } })
    },
    TEST_MS,
  )

  it(
    "notes a centre outside 400 to 750 nm as a model estimate and still saves it",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      await typeInto(user, within(dialog).getByRole("textbox", { name: m.equipment_name() }), "Far red")
      await addCustomRow(user, dialog)
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_centre()), "790")
      expect(within(dialog).getByText(m.equipment_passband_model_estimate({ min: "400", max: "750" }))).toBeVisible()
      await user.click(save(dialog))
      await waitFor(() => expect(host.sent("library_save_filter")).toHaveLength(1))
    },
    TEST_MS,
  )

  it(
    "lists a filter's passband summary in the Equipment list and its dialog, with no class label anywhere",
    async () => {
      serve()
      const user = renderAt("/settings/equipment")
      const row = (await screen.findByText("Ha 7 nm")).closest("tr") as HTMLElement
      expect(within(row).getByRole("rowheader", { name: "Ha" })).toBeVisible()
      expect(screen.queryByText(CLASS_LABEL)).toBeNull()
      await user.click(within(row).getByRole("button"))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}…?$`) }))
      const dialog = await screen.findByRole("dialog")
      expect(within(dialog).getByRole("status")).toHaveTextContent("Ha 7 nm")
      expect(within(rowOf(dialog, 1)).getByRole("combobox", { name: m.equipment_passband_line() })).toHaveTextContent(m.equipment_passband_line_option({ name: "Ha", centre: "656.3" }))
      expect(within(dialog).getByRole("combobox", { name: m.equipment_standard_filter() })).toHaveTextContent(m.equipment_passband_custom())
      expect(within(dialog).queryByText(CLASS_LABEL)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "reads in Brazilian Portuguese with its decimal comma",
    async () => {
      const host = serve()
      act(() => setLocale("pt-BR"))
      const user = renderAt("/settings/equipment")
      const dialog = await addFilter(user)
      await typeInto(user, within(dialog).getByRole("textbox", { name: m.equipment_name() }), "Longe")
      await addCustomRow(user, dialog)
      await choose(user, rowOf(dialog, 1), m.equipment_passband_width(), m.equipment_passband_custom())
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_centre()), "790.5")
      await typeInto(user, input(rowOf(dialog, 1), m.equipment_passband_width()), "10")
      expect(within(dialog).getByRole("status")).toHaveTextContent("790,5 nm (10 nm)")
      expect(within(dialog).getByText(m.equipment_passband_model_estimate({ min: "400", max: "750" }))).toBeVisible()
      await user.click(save(dialog))
      await waitFor(() => expect(host.sent("library_save_filter")).toHaveLength(1))
      expect(host.sent("library_save_filter")[0]).toMatchObject({ input: { passbands: [{ centreNm: 790.5, fwhmNm: 10 }] } })
    },
    TEST_MS,
  )
})
