/**
 * Settings › Matching (CAL-FR-24, J41 S16b): the thresholds read as one
 * table of Setting, Value and Unit, grouped Framing, Flats, Darks and Bias,
 * a threshold with no value reads "–" with its unit, and the default View
 * mode is not here (it moved to Settings › Applications, PREP-FR-04). Moon
 * limits read and save the library planning criteria (D-W175), never the
 * workflow settings.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { numberText } from "@/lib/format"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { LIBRARY_CRITERIA, WORKFLOW, catalog, settingsHost } from "./__fixtures__/settings-host"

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
  const host = settingsHost(catalog({ workflow }))
  mockIPC(host.handler)
  const history = createMemoryHistory({ initialEntries: ["/settings/matching"] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  return host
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
      expect(groups).toEqual([m.equipment_matching_framing(), m.calibration_heading_flats(), m.calibration_heading_darks(), m.calibration_heading_bias()])
      expect(cells(within(table).getByRole("row", { name: new RegExp(m.equipment_matching_centre()) }))).toEqual([m.equipment_matching_centre(), "5", m.settings_unit_arcmin()])
      const sections: Record<string, string[]> = {}
      let current = ""
      for (const row of within(table).getAllByRole("row")) {
        const head = within(row).queryAllByRole("rowheader")[0]
        if (head?.getAttribute("scope") === "rowgroup") sections[(current = head.textContent ?? "")] = []
        else if (current) sections[current]?.push(cells(row)[0] ?? "")
      }
      const window = m.equipment_matching_window_days()
      const common = [m.domain_criterion_gain(), m.domain_criterion_offset(), m.domain_criterion_binning(), m.settings_matching_check_readout(), m.domain_token_set_temp()]
      const temperature = [m.equipment_matching_temp_tolerance(), m.equipment_matching_drift_warning()]
      expect(sections[m.calibration_heading_darks()]).toEqual([window, ...temperature, m.domain_criterion_exposure(), ...common])
      expect(sections[m.calibration_heading_bias()]).toEqual([window, ...temperature, ...common])
      // Unset by default: an exact set-temperature match and no drift caution (CAL-FR-21, CAL-FR-24).
      for (const setting of temperature) {
        for (const row of within(table).getAllByRole("row", { name: new RegExp(`^${setting}`) })) {
          expect(cells(row)).toEqual([setting, "–", m.settings_unit_celsius()])
        }
      }
      const darkRows = within(table).getAllByRole("row", { name: new RegExp(window) })
      expect(darkRows.map(cells)).toEqual([[window, "90", m.calibration_unit_days()], [window, "90", m.calibration_unit_days()]])
      // The engine compares these by equal values (calibration.rs `exact`/`pair`), so each reads exact match with no unit.
      for (const setting of [m.domain_criterion_exposure(), ...common]) {
        for (const row of within(table).getAllByRole("row", { name: new RegExp(`^${setting}`) })) {
          expect(cells(row)).toEqual([setting, m.settings_matching_check_value(), "–"])
        }
      }
      expect(m.settings_matching_check_value()).toBe("Exact match")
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

  it(
    "offers a tip on the threshold rows and on the raw-frame retention row, without opening Edit",
    async () => {
      renderMatching()
      const table = await screen.findByRole("table", { name: m.settings_label_matching() })
      const window = within(table).getByRole("row", { name: new RegExp(m.equipment_matching_window_nights()) })
      expect(within(window).getByRole("note", { name: new RegExp(m.equipment_matching_window_nights_tip().slice(0, 20)) })).toBeInTheDocument()
      const keep = screen.getByText(m.settings_keep_raws()).closest("div") as HTMLElement
      expect(within(keep).getByRole("note", { name: new RegExp(m.settings_keep_raws_tip().slice(0, 10)) })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows the library criteria's Moon curves and saves a Moon limits edit as the library criteria at their revision",
    async () => {
      const user = userEvent.setup()
      const host = renderMatching()
      const section = (await screen.findByRole("heading", { name: m.tonight_moon_limits() })).closest("section") as HTMLElement
      const ha = LIBRARY_CRITERIA.criteria.moon.Ha
      expect(within(section).getByText(m.tonight_avoidance({ separation: numberText(ha.distanceDeg), width: numberText(ha.widthDays) }))).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: new RegExp(`^${m.tonight_moon_limits()}`) }))
      const dialog = await screen.findByRole("dialog", { name: m.tonight_moon_limits() })
      const oiii = within(dialog).getByRole("spinbutton", { name: m.moon_limits_cell({ band: "OIII", field: m.tonight_curve_separation() }) })
      await user.clear(oiii)
      await user.type(oiii, "90")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))

      await waitFor(() => expect(host.sent("planning_save_library_criteria")).toHaveLength(1))
      const moon = { ...LIBRARY_CRITERIA.criteria.moon, OIII: { distanceDeg: 90, widthDays: LIBRARY_CRITERIA.criteria.moon.OIII.widthDays } }
      expect(host.sent("planning_save_library_criteria")).toEqual([{ criteria: { ...LIBRARY_CRITERIA.criteria, moon }, expectedRevision: LIBRARY_CRITERIA.revision }])
      expect(host.sent("workflow_settings_save")).toEqual([])
      expect(host.state.libraryCriteria).toEqual({ criteria: { ...LIBRARY_CRITERIA.criteria, moon }, revision: LIBRARY_CRITERIA.revision + 1 })
    },
    TEST_MS,
  )
})
