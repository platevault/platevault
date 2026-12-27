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

function renderMatching(workflow = WORKFLOW, plateSolve?: (command: string) => unknown) {
  const host = settingsHost(catalog({ workflow }))
  mockIPC((command, args) => (command.startsWith("plate_solve_") && plateSolve ? plateSolve(command) : host.handler(command, args)))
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

  it(
    "shows the plate-solve setting and the catalogue state, offers Download while it is missing, and saves the switch",
    async () => {
      const user = userEvent.setup()
      const calls: string[] = []
      const host = renderMatching(WORKFLOW, (command) => {
        calls.push(command)
        return command === "plate_solve_status" ? { state: "idle" } : null
      })
      const section = (await screen.findByRole("heading", { name: m.plate_solve_action() })).closest("section") as HTMLElement
      expect(within(section).getByText(m.plate_solve_auto())).toBeInTheDocument()
      expect(await within(section).findByText(m.plate_solve_catalogue_idle())).toBeInTheDocument()
      await user.click(within(section).getByRole("button", { name: m.plate_solve_download() }))
      await waitFor(() => expect(calls).toContain("plate_solve_prepare"))

      await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.settings_edit()}`) }))
      const dialog = await screen.findByRole("dialog")
      await user.click(within(dialog).getByRole("switch", { name: m.plate_solve_auto() }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("workflow_settings_save")).toHaveLength(1))
      expect(host.state.workflow.settings.plateSolve).toEqual({ auto: false })
    },
    TEST_MS,
  )

  it(
    "edits the file-name keywords, saves them in the workflow settings and restores the defaults",
    async () => {
      const user = userEvent.setup()
      const host = renderMatching()
      const section = (await screen.findByRole("heading", { name: m.settings_file_name_keywords() })).closest("section") as HTMLElement
      expect(within(section).getByText("GAIN")).toBeInTheDocument()
      expect(within(section).getByRole("button", { name: new RegExp(`^${m.settings_restore_defaults()}`) })).toHaveAttribute("aria-disabled", "true")

      await user.click(within(section).getByRole("button", { name: new RegExp(`^${m.settings_file_name_edit()}`) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_file_name_keywords() })
      const gain = within(dialog).getByRole("textbox", { name: new RegExp(`^${m.session_field_gain()}`) })
      await user.clear(gain)
      await user.type(gain, "GAIN, ISO ISO")
      await user.click(within(dialog).getByRole("switch", { name: new RegExp(`^${m.settings_file_name_override()}`) }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))

      await waitFor(() => expect(host.sent("workflow_settings_save")).toHaveLength(1))
      const saved = host.state.workflow.settings.keywordMatching
      expect(saved.pathOverridesHeader).toBe(true)
      expect(saved.rules.find((rule) => rule.field === "gain")?.keys).toEqual(["GAIN", "ISO"])
      expect(saved.rules.find((rule) => rule.field === "exposure")?.keys).toEqual(["EXPOSURE", "EXPTIME", "EXP"])

      const restore = new RegExp(`^${m.settings_restore_defaults()}`)
      await waitFor(() => expect(screen.getByRole("button", { name: restore })).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(screen.getByRole("button", { name: restore }))
      const confirm = await screen.findByRole("alertdialog")
      expect(within(confirm).getByText(m.settings_restore_file_name_title())).toBeInTheDocument()
      await user.click(within(confirm).getByRole("button", { name: restore }))
      await waitFor(() => expect(host.sent("workflow_settings_save")).toHaveLength(2))
      expect(host.state.workflow.settings.keywordMatching).toEqual(WORKFLOW.settings.keywordMatching)
    },
    TEST_MS,
  )

  it(
    "refuses a keyword with an underscore before saving",
    async () => {
      const user = userEvent.setup()
      const host = renderMatching()
      const section = (await screen.findByRole("heading", { name: m.settings_file_name_keywords() })).closest("section") as HTMLElement
      await user.click(within(section).getByRole("button", { name: new RegExp(`^${m.settings_file_name_edit()}`) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_file_name_keywords() })
      const gain = within(dialog).getByRole("textbox", { name: new RegExp(`^${m.session_field_gain()}`) })
      await user.clear(gain)
      await user.type(gain, "GAIN_X")
      expect(within(dialog).getByText(m.settings_file_name_key_invalid({ name: "GAIN_X", max: 32 }))).toBeInTheDocument()
      // FR-046: Save stays available; pressed, it focuses the invalid keyword field and writes nothing.
      await user.click(within(dialog).getAllByRole("textbox")[0]!)
      expect(gain).not.toHaveFocus()
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(gain).toHaveFocus()
      expect(gain).toBeInvalid()
      expect(host.sent("workflow_settings_save")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "shows download progress as a percentage with Cancel",
    async () => {
      renderMatching(WORKFLOW, (command) => (command === "plate_solve_status" ? { state: "downloading", received: 5, total: 20 } : null))
      expect(await screen.findByText(m.plate_solve_catalogue_downloading({ progress: "25%" }))).toBeInTheDocument()
      expect(screen.getByRole("button", { name: m.verb_cancel() })).toBeInTheDocument()
    },
    TEST_MS,
  )
})
