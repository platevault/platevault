/**
 * Settings › Equipment's sections, Add equipment menu, rig pickers, field of
 * view and dated rig versions (J15 S1-S3a; PLAN-EQ-FR-01/02/05/07) over the
 * settings host, in both locales. Saves of telescopes and rig versions are
 * answered here, over the host's reads.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest"
import type { Rig, RigVersion_Deserialize, Telescope, TelescopeSaveInput } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { formatDegrees, formatNight } from "@/lib/format"
import { DEFAULT_LOCALE, LOCALES, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, refusal, settingsHost } from "./__fixtures__/settings-host"
import { today } from "./rig-history"

const TEST_MS = 30_000

/** The settings host, with telescope saves and version adds answered here; `fail` makes a read refuse. */
function serve(opts: { fail?: string; fieldOfView?: Rig["fieldOfView"] } = {}) {
  const base = catalog()
  const rig = base.rigs[0] as Rig
  base.rigs = [{ ...rig, fieldOfView: opts.fieldOfView ?? null }]
  const host = settingsHost(base)
  const saved: { telescopes: TelescopeSaveInput[]; versions: RigVersion_Deserialize[] } = { telescopes: [], versions: [] }
  mockIPC((command, args) => {
    if (command === opts.fail) throw refusal("persistence_failure")
    const a = (args ?? {}) as { input?: TelescopeSaveInput; version?: RigVersion_Deserialize }
    if (command === "library_save_telescope" && a.input) {
      saved.telescopes.push(a.input)
      return { id: a.input.id ?? "tel-new", name: a.input.name, focalLengthMm: a.input.focalLengthMm, revision: 1 } satisfies Telescope
    }
    if (command === "library_add_rig_version" && a.version) {
      saved.versions.push(a.version)
      return a.version
    }
    return host.handler(command, args)
  })
  return { host, saved }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  return { user: userEvent.setup() }
}

const named = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}…?$`)

async function addFromMenu(user: ReturnType<typeof userEvent.setup>, item: string) {
  await user.click(await screen.findByRole("button", { name: m.equipment_add_menu() }))
  await user.click(await screen.findByRole("menuitem", { name: named(item) }))
  return screen.findByRole("dialog")
}

async function editRig(user: ReturnType<typeof userEvent.setup>) {
  const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
  await user.click(within(row).getByRole("button", { name: /RedCat 51/ }))
  await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
  return screen.findByRole("dialog")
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
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

describe.each(LOCALES)("Settings › Equipment sections in %s", (locale) => {
  beforeEach(() => {
    act(() => setLocale(locale))
  })

  it(
    "shows a section each for rigs, cameras, telescopes, reducers and filters; an empty one keeps its own Add",
    async () => {
      serve()
      renderAt("/settings/equipment")
      await screen.findByRole("rowheader", { name: "Esprit 100" })
      for (const title of [m.project_rigs(), m.equipment_cameras(), m.equipment_telescopes(), m.equipment_reducers(), m.equipment_filters()]) {
        expect(await screen.findByRole("heading", { name: title })).toBeInTheDocument()
      }
      const esprit = (await screen.findByRole("rowheader", { name: "Esprit 100" })).closest("tr") as HTMLElement
      expect(within(esprit).getByRole("cell", { name: "550" })).toBeInTheDocument()
      expect(await screen.findByText(m.equipment_no_reducers())).toBeInTheDocument()
      expect(screen.getByRole("button", { name: named(m.equipment_add_reducer()) })).toBeInTheDocument()
      // The rig's version names the RedCat telescope and camera: their Used by lists it.
      const redcat = (await screen.findByRole("rowheader", { name: "William Optics RedCat 51" })).closest("tr") as HTMLElement
      expect(await within(redcat).findByRole("link", { name: m.equipment_used_by_rigs({ count: 1 }) })).toBeInTheDocument()
      expect(within(esprit).getByRole("cell", { name: "–" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "a failed telescope read shows its own error with Retry, and the other sections still load",
    async () => {
      serve({ fail: "library_list_telescopes" })
      renderAt("/settings/equipment")
      expect(await screen.findByRole("rowheader", { name: "RedCat 51" })).toBeInTheDocument()
      expect(await screen.findByRole("rowheader", { name: "ASI2600MM" })).toBeInTheDocument()
      const section = (await screen.findByRole("heading", { name: m.equipment_telescopes() })).closest("section") as HTMLElement
      expect(await within(section).findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
      expect(within(section).queryByRole("table")).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "Add equipment offers Camera, Telescope, Reducer, Filter and Rig; a blank telescope name is refused before any request",
    async () => {
      const { saved } = serve()
      const { user } = renderAt("/settings/equipment")
      await user.click(await screen.findByRole("button", { name: m.equipment_add_menu() }))
      const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent?.replace(/…$/, ""))
      expect(items).toEqual([m.equipment_camera(), m.equipment_telescope(), m.equipment_reducer(), m.equipment_filter(), m.equipment_rig()])
      await user.keyboard("{Escape}")
      const dialog = await addFromMenu(user, m.equipment_telescope())
      const save = () => within(dialog).getByRole("button", { name: m.settings_save() })
      expect(save()).toHaveAttribute("aria-disabled", "true")
      await user.click(save())
      expect(saved.telescopes).toEqual([])
      await user.type(within(dialog).getByRole("textbox", { name: m.equipment_name() }), "Esprit 120")
      await user.click(save())
      await waitFor(() => expect(saved.telescopes).toHaveLength(1))
      expect(saved.telescopes[0]).toMatchObject({ name: "Esprit 120" })
    },
    TEST_MS,
  )

  it(
    "shows the field of view the library returns, and Unknown without one",
    async () => {
      serve({ fieldOfView: { widthDeg: 5.38, heightDeg: 3.6 } })
      renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      expect(within(row).getByRole("cell", { name: m.equipment_fov_value({ width: formatDegrees(5.38), height: formatDegrees(3.6) }) })).toBeInTheDocument()
      cleanup()
      serve({ fieldOfView: { widthDeg: null, heightDeg: null } })
      renderAt("/settings/equipment")
      const unknown = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      expect(within(unknown).getByRole("cell", { name: m.status_unknown() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "lists the rig's versions, and a telescope change adds one from today while a rename adds none",
    async () => {
      const { saved, host } = serve()
      const { user } = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      await user.hover(await within(row).findByRole("link", { name: formatNight("2026-09-01", true) }))
      expect(await screen.findByText(`${m.equipment_version_current({ night: formatNight("2026-09-01", true) })} · ASI2600MM · William Optics RedCat 51 · 250 mm`, { exact: false })).toBeInTheDocument()
      await user.unhover(within(row).getByRole("link", { name: formatNight("2026-09-01", true) }))

      // A rename: no version, no date field.
      let dialog = await editRig(user)
      expect(within(dialog).queryByRole("textbox", { name: m.equipment_version_from() })).not.toBeInTheDocument()
      const name = within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })
      await user.clear(name)
      await user.type(name, "RedCat wide")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("library_save_equipment")).toHaveLength(1))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(saved.versions).toEqual([])

      // A telescope change: the date field shows today, and Save adds that version.
      const renamed = (await screen.findByRole("rowheader", { name: "RedCat wide" })).closest("tr") as HTMLElement
      await user.click(within(renamed).getByRole("button", { name: /RedCat wide/ }))
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      dialog = await screen.findByRole("dialog")
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      expect(from).toHaveValue(today())
      await user.clear(from)
      await user.type(from, "2026-13-40")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.equipment_error_date())).toBeInTheDocument()
      expect(saved.versions).toEqual([])
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(saved.versions).toHaveLength(1))
      expect(saved.versions[0]).toMatchObject({ rigId: "rig-1", validFrom: "2026-11-02", optics: { cameraId: "cam-1", telescopeId: "tel-esprit", focalLengthMm: "550", reducerId: null } })
      expect(host.state.rigs[0]?.equipment).toMatchObject({ telescope: "Esprit 100", focalLengthMm: 550 })
    },
    TEST_MS,
  )
})
