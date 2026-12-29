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
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Rig, RigVersion_Deserialize, Telescope, TelescopeSaveInput } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { formatDegrees, formatList, formatNight } from "@/lib/format"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, refusal, settingsHost } from "./__fixtures__/settings-host"
import { today } from "./rig-history"

const TEST_MS = 30_000

/**
 * The settings host, with telescope saves and version adds answered here;
 * `fail` makes a command refuse, `failOnce` only its first call, and `hold`
 * keeps a command's answers until `release()`. `failAfterFirst` refuses every
 * call of a command after its first.
 * `extraRigs` adds rigs after RedCat 51. `before` runs ahead of each call, with
 * the host and the number of earlier calls of that command.
 */
function serve(opts: { fail?: string; failOnce?: string; failAfterFirst?: string; refuseOnce?: string; loseOnce?: string; hold?: string; fieldOfView?: Rig["fieldOfView"]; extraRigs?: Rig[]; telescopes?: Telescope[]; before?: (command: string, n: number, host: ReturnType<typeof settingsHost>) => void } = {}) {
  const base = catalog()
  const rig = base.rigs[0] as Rig
  base.rigs = [{ ...rig, fieldOfView: opts.fieldOfView ?? null }, ...(opts.extraRigs ?? [])]
  const host = settingsHost(base)
  const saved: { telescopes: TelescopeSaveInput[]; versions: RigVersion_Deserialize[] } = { telescopes: [], versions: [] }
  let failedOnce = false
  let lostOnce = false
  let calls = 0
  let release = () => {}
  const counts = new Map<string, number>()
  const held = new Promise<void>((resolve) => {
    release = resolve
  })
  mockIPC(async (command, args) => {
    const n = counts.get(command) ?? 0
    counts.set(command, n + 1)
    opts.before?.(command, n, host)
    if (command === opts.fail) throw refusal("persistence_failure")
    if (command === opts.failAfterFirst && calls++ > 0) host.fail(command, "persistence_failure")
    if (command === opts.failOnce && !failedOnce) {
      failedOnce = true
      throw refusal("persistence_failure")
    }
    if (command === opts.refuseOnce && !failedOnce) {
      failedOnce = true
      throw refusal("invalid_input", "none")
    }
    if (command === opts.hold) await held
    const a = (args ?? {}) as { input?: TelescopeSaveInput; version?: RigVersion_Deserialize }
    if (command === "library_save_telescope" && a.input) {
      saved.telescopes.push(a.input)
      return { id: a.input.id ?? "tel-new", name: a.input.name, focalLengthMm: a.input.focalLengthMm, revision: 1 } satisfies Telescope
    }
    if (command === "library_add_rig_version" && a.version) {
      const version = a.version
      // As in the library: the same id again is the same version; a date the rig has already is refused.
      const again = saved.versions.find((v) => v.id === version.id)
      if (again && JSON.stringify(again) !== JSON.stringify(version)) throw refusal("invalid_input", "none")
      if (!again && saved.versions.some((v) => v.rigId === version.rigId && v.validFrom === version.validFrom)) throw refusal("invalid_input", "none")
      if (!again) saved.versions.push(version)
      if (command === opts.loseOnce && !lostOnce) {
        lostOnce = true
        throw refusal("persistence_failure")
      }
      return version
    }
    if (command === "library_list_telescopes" && opts.telescopes) return opts.telescopes
    if (command === "library_list_rig_versions") {
      const listed = host.handler(command, args) as RigVersion_Deserialize[]
      return [...listed, ...saved.versions.filter((v) => v.rigId === (args as { rigId: string }).rigId)]
    }
    if (command === opts.loseOnce && !lostOnce) {
      // The write commits, then its reply is lost.
      const answer = host.handler(command, args)
      lostOnce = true
      await answer
      throw refusal("persistence_failure")
    }
    return host.handler(command, args)
  })
  return { host, saved, release, calls: (command: string) => counts.get(command) ?? 0 }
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

type Host = ReturnType<typeof settingsHost>

/** Another editor saves the rig: `patch` over it, at the next revision. */
function otherEditorSaves(host: Host, patch: Partial<Rig["equipment"]>) {
  const [rig, ...rest] = host.state.rigs
  if (rig) host.state.rigs = [{ ...rig, equipment: { ...rig.equipment, ...patch, decisionRevision: rig.equipment.decisionRevision + 1 } }, ...rest]
  return true
}

async function pickDate(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement) {
  const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
  await user.clear(from)
  await user.type(from, "2026-11-02")
}

async function rename(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement, to: string) {
  const name = within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })
  await user.clear(name)
  await user.type(name, to)
}

const retryOrSave = () => new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`)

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

describe("Settings › Equipment sections", () => {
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
    "an empty section shows no stray Plus icon, only the Add button's own",
    async () => {
      serve()
      renderAt("/settings/equipment")
      const section = (await screen.findByText(m.equipment_no_reducers())).closest("section") as HTMLElement
      const add = within(section).getByRole("button", { name: named(m.equipment_add_reducer()) })
      const plusIcons = Array.from(section.querySelectorAll("svg.lucide-plus"))
      expect(plusIcons.length).toBeGreaterThan(0)
      expect(plusIcons.filter((icon) => !add.contains(icon))).toEqual([])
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
      // FR-046: Save stays available; with the name blank it focuses the Name field and writes nothing.
      await user.click(save())
      expect(within(dialog).getByRole("textbox", { name: m.equipment_name() })).toHaveFocus()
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

  it(
    "a start date the rig already has a version from is refused before any write, and the rig stays as it was",
    async () => {
      const { saved, host } = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-09-01")
      const save = within(dialog).getByRole("button", { name: m.settings_save() })
      await user.click(save)
      expect(await within(dialog).findByText(m.equipment_error_version_date())).toBeInTheDocument()
      expect(from).toHaveFocus()
      expect(host.sent("library_save_equipment")).toEqual([])
      expect(saved.versions).toEqual([])
      expect(host.state.rigs[0]?.equipment).toMatchObject({ telescope: "William Optics RedCat 51", focalLengthMm: 250 })
    },
    TEST_MS,
  )

  it(
    "after a refused version, a Save with a changed draft saves the rig again before the version",
    async () => {
      const { saved, host } = serve({ refuseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      // The rig was saved, then put back once its version was refused.
      expect(host.sent("library_save_equipment")).toHaveLength(2)
      expect(host.state.rigs[0]?.equipment).toMatchObject({ telescope: "William Optics RedCat 51" })
      const name = within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })
      await user.clear(name)
      await user.type(name, "RedCat B")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(saved.versions).toHaveLength(1))
      // The save, the undo after the refused version, and the save of the changed draft.
      expect(host.sent("library_save_equipment")).toHaveLength(3)
      expect(host.state.rigs[0]?.equipment).toMatchObject({ name: "RedCat B", telescope: "Esprit 100" })
    },
    TEST_MS,
  )

  it(
    "a version whose reply was lost is sent again unchanged before a changed draft is saved, and that change waits for the next Save",
    async () => {
      const { saved, host } = serve({ loseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      const focal = within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      await user.clear(focal)
      await user.type(focal, "600")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      // The lost version is the one saved, once; the rig was not written again with the new focal length.
      expect(saved.versions).toHaveLength(1)
      expect(saved.versions[0]?.optics).toMatchObject({ telescopeId: "tel-esprit", focalLengthMm: "550" })
      expect(host.sent("library_save_equipment")).toHaveLength(1)
      expect(host.state.rigs[0]?.equipment.focalLengthMm).toBe(550)
      // The next Save saves the change, from a date the rig has no version from.
      expect(within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })).toHaveValue(600)
      expect(await within(dialog).findByText(m.equipment_error_version_date())).toBeInTheDocument()
      await user.clear(from)
      await user.type(from, "2026-11-03")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.equipment.focalLengthMm).toBe(600)
      expect(saved.versions.map((v) => [v.validFrom, v.optics.focalLengthMm])).toEqual([
        ["2026-11-02", "550"],
        ["2026-11-03", "600"],
      ])
    },
    TEST_MS,
  )

  it(
    "a Retry of a rig save whose reply was lost keeps the new telescope in the rig and its version, with a change made since",
    async () => {
      const { saved, host } = serve({ loseOnce: "library_save_equipment" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      const focal = within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      await user.clear(focal)
      await user.type(focal, "600")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.equipment).toMatchObject({ telescope: "Esprit 100", focalLengthMm: 600 })
      expect(saved.versions.map((v) => [v.validFrom, v.optics.telescopeId, v.optics.focalLengthMm])).toEqual([["2026-11-02", "tel-esprit", "600"]])
    },
    TEST_MS,
  )

  it(
    "a Retry of a rig save whose reply was lost keeps a telescope saved elsewhere since, and its version records the telescope that write sent",
    async () => {
      const { saved, host } = serve({ loseOnce: "library_save_equipment" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // Another editor saves RedCat 51 after this write committed.
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, equipment: { ...rig.equipment, telescope: "William Optics RedCat 51", focalLengthMm: 250, decisionRevision: rig.equipment.decisionRevision + 1 } }]
      const name = within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })
      await user.clear(name)
      await user.type(name, "RedCat B")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.equipment).toMatchObject({ name: "RedCat B", telescope: "William Optics RedCat 51", focalLengthMm: 250 })
      expect(saved.versions.map((v) => [v.validFrom, v.optics.telescopeId, v.optics.focalLengthMm])).toEqual([["2026-11-02", "tel-esprit", "550"]])
    },
    TEST_MS,
  )

  it(
    "Cancel after a refused version leaves the rig as it was, with no version",
    async () => {
      const { saved, host } = serve({ refuseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(saved.versions).toEqual([])
      expect(host.state.rigs[0]?.equipment).toMatchObject({ name: "RedCat 51", telescope: "William Optics RedCat 51", focalLengthMm: 250 })
    },
    TEST_MS,
  )

  it(
    "a version refused after a Retry puts back only this dialog's changes, and keeps a telescope another editor cleared",
    async () => {
      const { saved, host } = serve({ loseOnce: "library_save_equipment", refuseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // The Esprit write committed; another editor then clears the telescope.
      const [rig] = host.state.rigs
      expect(rig?.equipment).toMatchObject({ telescope: "Esprit 100" })
      if (rig) host.state.rigs = [{ ...rig, equipment: { ...rig.equipment, telescope: null, decisionRevision: rig.equipment.decisionRevision + 1 } }]
      const name = within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })
      await user.clear(name)
      await user.type(name, "RedCat B")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      // The rename and the focal length are put back; the other editor's cleared telescope stays.
      await waitFor(() => expect(host.state.rigs[0]?.equipment).toMatchObject({ name: "RedCat 51", telescope: null, focalLengthMm: 250 }))
      expect(saved.versions).toEqual([])
    },
    TEST_MS,
  )

  it(
    "Cancel after a refused version whose undo failed closes and says the rig is saved without its version",
    async () => {
      const { saved, host } = serve({ refuseOnce: "library_add_rig_version", failAfterFirst: "library_save_equipment" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      await pickDate(user, dialog)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.equipment_rig_saved_without_version())).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      // Cancel tries the undo once more; when it fails too, the dialog still closes, and a notice names what is left.
      expect(await screen.findByText(m.equipment_rig_closed_without_version({ name: "RedCat 51" }))).toBeInTheDocument()
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.sent("library_save_equipment")).toHaveLength(3)
      expect(host.state.rigs[0]?.equipment).toMatchObject({ telescope: "Esprit 100" })
      expect(saved.versions).toEqual([])
    },
    TEST_MS,
  )

  it(
    "after a rename conflict, a refused version's undo puts back the name and keeps the focal length another editor saved",
    async () => {
      // Calls of library_save_equipment: the 500 mm write, its retry, the rename; another editor saves 600 mm just before the rename.
      const { saved, host } = serve({
        loseOnce: "library_save_equipment",
        refuseOnce: "library_add_rig_version",
        before: (command, n, h) => {
          if (command === "library_save_equipment" && n === 2) otherEditorSaves(h, { focalLengthMm: 600 })
        },
      })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      const focal = within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      await user.clear(focal)
      await user.type(focal, "500")
      await pickDate(user, dialog)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      await rename(user, dialog, "RedCat B")
      await user.click(within(dialog).getByRole("button", { name: retryOrSave() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(focal).toHaveValue(600)
      await user.click(within(dialog).getByRole("button", { name: retryOrSave() }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      await waitFor(() => expect(host.state.rigs[0]?.equipment).toMatchObject({ name: "RedCat 51", focalLengthMm: 600 }))
      expect(within(dialog).getByText(m.equipment_rig_kept_other_edits({ fields: formatList([m.equipment_native_focal_length()]) }))).toBeInTheDocument()
      expect(saved.versions).toEqual([])
    },
    TEST_MS,
  )

  // Each interleaving of this dialog's writes with another editor's, ending in a refused version: the other editor's
  // focal length is never written over, the undo puts back what is still this dialog's, and Cancel closes.
  it.each([
    {
      name: "a lost rig reply, then another editor's write, then a Retry",
      opts: { loseOnce: "library_save_equipment" },
      between: (h: Host) => otherEditorSaves(h, { focalLengthMm: 600 }),
    },
    {
      name: "a lost rig reply, a rename, and another editor's write just before the rename (a conflict)",
      opts: { loseOnce: "library_save_equipment", before: (command: string, n: number, h: Host) => command === "library_save_equipment" && n === 2 && otherEditorSaves(h, { focalLengthMm: 600 }) },
      renamed: true,
    },
    {
      name: "another editor's write between the rig save and its version",
      opts: { before: (command: string, n: number, h: Host) => command === "library_add_rig_version" && n === 0 && otherEditorSaves(h, { focalLengthMm: 600 }) },
    },
    {
      name: "another editor's write just before the undo",
      opts: { before: (command: string, n: number, h: Host) => command === "library_save_equipment" && n === 1 && otherEditorSaves(h, { focalLengthMm: 600 }) },
    },
  ])(
    "interleaving: $name never writes over another editor's value",
    async ({ opts, between, renamed }: { opts: Parameters<typeof serve>[0]; between?: (h: Host) => void; renamed?: boolean }) => {
      let theirs = false
      const overwritten: unknown[] = []
      const { saved, host, calls } = serve({
        ...opts,
        refuseOnce: "library_add_rig_version",
        before: (command, n, h) => {
          opts?.before?.(command, n, h)
          if (h.state.rigs[0]?.equipment.focalLengthMm === 600) theirs = true
          else if (theirs) overwritten.push(h.state.rigs[0]?.equipment.focalLengthMm)
        },
      })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      await pickDate(user, dialog)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      for (let step = 0; step < 4 && calls("library_add_rig_version") === 0; step++) {
        await waitFor(() => expect(within(dialog).getByRole("button", { name: retryOrSave() })).toBeEnabled())
        if (step === 0) between?.(host)
        if (step === 0 && renamed) await rename(user, dialog, "RedCat B")
        if (calls("library_add_rig_version") > 0) break
        await user.click(within(dialog).getByRole("button", { name: retryOrSave() }))
      }
      await waitFor(() => expect(calls("library_add_rig_version")).toBeGreaterThan(0))
      await waitFor(() => expect(within(dialog).getByRole("button", { name: retryOrSave() })).toBeEnabled())
      await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      if (host.state.rigs[0]?.equipment.focalLengthMm !== 600) overwritten.push(host.state.rigs[0]?.equipment.focalLengthMm)
      expect(theirs).toBe(true)
      expect(overwritten).toEqual([])
      expect(saved.versions).toEqual([])
    },
    TEST_MS,
  )

  it(
    "a Retry of a lost version refused for good sends the draft as it is then, at its new date",
    async () => {
      const { saved } = serve({ loseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // The lost version never committed: it is taken back before the Retry.
      saved.versions.length = 0
      saved.versions.push({ id: "other", rigId: "rig-1", validFrom: "2026-11-02", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, rotator: "unknown" })
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.action_failure_invalid_input())).toBeInTheDocument()
      saved.versions.length = 0
      await user.clear(from)
      await user.type(from, "2026-11-03")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(saved.versions.map((v) => v.validFrom)).toEqual(["2026-11-03"])
    },
    TEST_MS,
  )

  it(
    "a lost version that settles after only its date changed says which date was saved",
    async () => {
      const { saved } = serve({ loseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      await user.clear(from)
      await user.type(from, "2026-11-05")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.equipment_version_saved_from({ night: formatNight("2026-11-02", true) }))).toBeInTheDocument()
      // The saved version keeps its date: the next Save writes no second version.
      expect(screen.queryByRole("textbox", { name: m.equipment_version_from() })).not.toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(saved.versions.map((v) => v.validFrom)).toEqual(["2026-11-02"])
    },
    TEST_MS,
  )

  it(
    "a version after a lost rig reply records the optics that write sent, not a focal length saved elsewhere since",
    async () => {
      const { saved, host } = serve({ loseOnce: "library_save_equipment" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // Another writer sets the focal length after this write committed.
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, equipment: { ...rig.equipment, focalLengthMm: 250, decisionRevision: rig.equipment.decisionRevision + 1 } }]
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(saved.versions).toHaveLength(1))
      expect(saved.versions[0]?.optics).toMatchObject({ telescopeId: "tel-esprit", focalLengthMm: "550" })
      // A rename later adds no version, though the rig's focal length differs from that version (PLAN-EQ-FR-07).
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      const again = await editRig(user)
      const name = within(again).getByRole("textbox", { name: m.equipment_rig_name() })
      await user.clear(name)
      await user.type(name, "RedCat renamed")
      await user.click(within(again).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(host.state.rigs[0]?.equipment.name).toBe("RedCat renamed")
      expect(saved.versions).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "after a lost version settles, going back to the optics the dialog opened on still adds a version",
    async () => {
      const { saved } = serve({ loseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      const focal = within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      await user.clear(focal)
      await user.type(focal, "300")
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      await user.clear(focal)
      await user.type(focal, "250")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await within(dialog).findByText(m.equipment_version_saved_from({ night: formatNight("2026-11-02", true) }))).toBeInTheDocument()
      const later = await within(dialog).findByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(later)
      await user.type(later, "2026-11-03")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
      expect(saved.versions.map((v) => [v.validFrom, v.optics.focalLengthMm])).toEqual([
        ["2026-11-02", "300"],
        ["2026-11-03", "250"],
      ])
    },
    TEST_MS,
  )

  it(
    "a stale rig revision merges over the rig as saved elsewhere and keeps the picks the user made",
    async () => {
      const { host } = serve()
      const { user } = renderAt("/settings/equipment")
      const dialog = await editRig(user)
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      // Another writer saves the rig since this dialog read it.
      const [rig] = host.state.rigs
      if (rig) host.state.rigs = [{ ...rig, equipment: { ...rig.equipment, name: "RedCat elsewhere", decisionRevision: 7 } }]
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(within(dialog).getByRole("textbox", { name: m.equipment_rig_name() })).toHaveValue("RedCat elsewhere")
      expect(within(dialog).getByRole("combobox", { name: m.equipment_telescope() })).toHaveTextContent("Esprit 100")
      expect(within(dialog).getByRole("combobox", { name: m.equipment_camera() })).toHaveTextContent("ASI2600MM")
    },
    TEST_MS,
  )

  it(
    "Edit… waits for a failed camera read and for the rig's versions before it opens",
    async () => {
      serve({ fail: "library_list_cameras" })
      const { user } = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button", { name: /RedCat 51/ }))
      const edit = await screen.findByRole("menuitem", { name: named(m.settings_edit()) })
      expect(edit).toHaveAttribute("aria-disabled", "true")
      await user.click(edit)
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      cleanup()

      const { release } = serve({ hold: "library_list_rig_versions" })
      const late = renderAt("/settings/equipment")
      const heldRow = (await screen.findByRole("rowheader", { name: "RedCat 51" })).closest("tr") as HTMLElement
      await late.user.click(within(heldRow).getByRole("button", { name: /RedCat 51/ }))
      expect(await screen.findByRole("menuitem", { name: named(m.settings_edit()) })).toHaveAttribute("aria-disabled", "true")
      await late.user.keyboard("{Escape}")
      release()
      await within(heldRow).findByRole("link", { name: formatNight("2026-09-01", true) })
      const dialog = await editRig(late.user)
      // The draft starts from the current version: the reducer and telescope as recorded, so a rename adds no version.
      expect(within(dialog).queryByRole("textbox", { name: m.equipment_version_from() })).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "a new rig whose version settles later reads its own versions, so the saved date is refused before a write",
    async () => {
      const { saved } = serve({ loseOnce: "library_add_rig_version" })
      const { user } = renderAt("/settings/equipment")
      await screen.findByRole("rowheader", { name: "RedCat 51" })
      const dialog = await addFromMenu(user, m.equipment_rig())
      await user.type(within(dialog).getByRole("textbox", { name: m.equipment_rig_name() }), "Esprit")
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_camera() }))
      await user.click(await screen.findByRole("option", { name: "ASI2600MM" }))
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      const from = within(dialog).getByRole("textbox", { name: m.equipment_version_from() })
      await user.clear(from)
      await user.type(from, "2026-11-02")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_persistence_failure())).toBeInTheDocument()
      // The version committed though its reply was lost. Once it settles, the dialog reads the new rig's versions, so its date is taken.
      const focal = screen.getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      await user.clear(focal)
      await user.type(focal, "600")
      await user.click(screen.getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      expect(await screen.findByText(m.equipment_version_saved_from({ night: formatNight("2026-11-02", true) }))).toBeInTheDocument()
      expect(await screen.findByText(m.equipment_error_version_date())).toBeInTheDocument()
      expect(saved.versions.map((v) => v.validFrom)).toEqual(["2026-11-02"])
    },
    TEST_MS,
  )

  it(
    "a new rig without a focal length is refused inline before any write",
    async () => {
      const { host } = serve()
      const { user } = renderAt("/settings/equipment")
      await screen.findByRole("rowheader", { name: "RedCat 51" })
      const dialog = await addFromMenu(user, m.equipment_rig())
      await user.type(within(dialog).getByRole("textbox", { name: m.equipment_rig_name() }), "Esprit")
      // A focal length typed and then cleared: blank is an error, not Unknown.
      const focal = within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      await user.type(focal, "5")
      await user.clear(focal)
      const save = within(dialog).getByRole("button", { name: m.settings_save() })
      await user.click(save)
      expect(await within(dialog).findByText(m.equipment_error_mm())).toBeInTheDocument()
      // Main now also blocks a new rig without a camera, and focus goes to the first invalid field in order.
      expect(within(dialog).getByRole("combobox", { name: m.equipment_camera() })).toHaveFocus()
      expect(host.sent("library_save_equipment")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "a new rig with a camera and telescope but no focal length puts the blocker on the untouched focal length field and focuses it",
    async () => {
      // A telescope saved without a focal length leaves the field blank and untouched, so only its field blocker can mark it.
      const { host } = serve({ telescopes: [{ id: "tel-bare", name: "Bare OTA", focalLengthMm: null, revision: 1 }] })
      const { user } = renderAt("/settings/equipment")
      await screen.findByRole("rowheader", { name: "RedCat 51" })
      const dialog = await addFromMenu(user, m.equipment_rig())
      await user.type(within(dialog).getByRole("textbox", { name: m.equipment_rig_name() }), "Bare")
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_camera() }))
      await user.click(await screen.findByRole("option", { name: "ASI2600MM" }))
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Bare OTA" }))
      const focal = within(dialog).getByRole("spinbutton", { name: m.equipment_native_focal_length() })
      expect(focal).toHaveValue(null)
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.equipment_error_mm())).toBeInTheDocument()
      expect(focal).toHaveFocus()
      expect(host.sent("library_save_equipment")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "a Used by link opens the rig's own row, and ?rigId= marks that row; an unknown id marks none",
    async () => {
      const second: Rig = {
        ...structuredClone(catalog().rigs[0] as Rig),
        equipment: { ...(catalog().rigs[0] as Rig).equipment, id: "rig-2", name: "Esprit rig", telescope: "Esprit 100" },
        filters: { equipmentId: "rig-2", revision: 1, filters: [{ id: "f-ha", name: "Ha", matchValues: ["Ha"], passbands: [{ centreNm: 656.3, fwhmNm: 7 }], bands: ["Ha"] }] },
      }
      serve({ extraRigs: [second] })
      const { user } = renderAt("/settings/equipment")
      const current = () => screen.getAllByRole("row").filter((r) => r.getAttribute("aria-current") === "true").map((r) => within(r).queryByRole("rowheader")?.textContent)
      // The built-in filters have an Ha row too; the Filters list's Ha row is the one with Used by.
      await user.hover(await screen.findByRole("link", { name: m.equipment_used_by_rigs({ count: 2 }) }, { timeout: 5000 }))
      await user.click(await screen.findByRole("link", { name: "Esprit rig" }))
      await waitFor(() => expect(current()).toEqual(["Esprit rig"]))
      // Focus lands on the row's own actions, not on a control inside a cell.
      const marked = screen.getAllByRole("row").find((r) => r.getAttribute("aria-current") === "true") as HTMLElement
      await waitFor(() => expect(document.activeElement).toBe(marked.querySelector("[data-row-actions]")))
      cleanup()

      serve({ extraRigs: [second] })
      renderAt("/settings/equipment?rigId=rig-2")
      await screen.findByRole("rowheader", { name: "Esprit rig" })
      await waitFor(() => expect(current()).toEqual(["Esprit rig"]))
      cleanup()

      serve({ extraRigs: [second] })
      renderAt("/settings/equipment?rigId=nope")
      await screen.findByRole("rowheader", { name: "Esprit rig" })
      expect(current()).toEqual([])
    },
    TEST_MS,
  )
})
