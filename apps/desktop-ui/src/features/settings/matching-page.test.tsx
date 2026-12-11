/**
 * Settings › Matching (CAL-FR-24, J41 S16b): the thresholds read as one
 * table of Setting, Value and Unit, grouped Framing, Flats, Darks and Bias,
 * a threshold with no value reads "–" with its unit, and the default View
 * mode is not here (it moved to Settings › Applications, PREP-FR-04).
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, within } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { WORKFLOW, catalog, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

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

function renderMatching(workflow = WORKFLOW) {
  mockIPC(settingsHost(catalog({ workflow })).handler)
  const history = createMemoryHistory({ initialEntries: ["/settings/matching"] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
}

/** A row's cells as text: Setting, Value, Unit. */
const cells = (row: HTMLElement) => [...within(row).getAllByRole("rowheader"), ...within(row).getAllByRole("cell")].map((c) => c.textContent)

describe("Settings › Matching", () => {
  it(
    "shows the thresholds as one Setting, Value and Unit table grouped Framing, Flats, Darks and Bias",
    async () => {
      renderMatching()
      const table = await screen.findByRole("table", { name: m.settings_label_matching() })
      expect(screen.getAllByRole("table").filter((t) => t.closest("main") === table.closest("main")).length).toBe(1)
      expect(within(table).getAllByRole("columnheader").map((h) => h.textContent)).toEqual([m.settings_matching_col_setting(), m.settings_matching_col_value(), m.settings_matching_col_unit()])
      const groups = within(table).getAllByRole("rowheader").filter((h) => h.getAttribute("scope") === "rowgroup").map((h) => h.textContent)
      expect(groups).toEqual([m.equipment_matching_framing(), m.calibration_heading_flats(), m.settings_joined({ first: m.calibration_heading_darks(), second: m.calibration_heading_bias() })])
      expect(cells(within(table).getByRole("row", { name: new RegExp(m.equipment_matching_centre()) }))).toEqual([m.equipment_matching_centre(), "5", m.settings_unit_arcmin()])
      expect(cells(within(table).getByRole("row", { name: new RegExp(m.equipment_matching_window_days()) }))).toEqual([m.equipment_matching_window_days(), "90", m.calibration_unit_days()])
      expect(screen.queryByText(m.settings_default_input_mode())).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "reads a threshold with no value as – and keeps its unit",
    async () => {
      renderMatching({ ...WORKFLOW, settings: { ...WORKFLOW.settings, framing: { ...WORKFLOW.settings.framing, maxRotationDeg: null } } })
      const table = await screen.findByRole("table", { name: m.settings_label_matching() })
      expect(cells(within(table).getByRole("row", { name: new RegExp(m.equipment_matching_rotation()) }))).toEqual([m.equipment_matching_rotation(), "–", m.criteria_unit_degrees()])
    },
    TEST_MS,
  )
})
