/**
 * Settings › Equipment name-only rigs (era7p UI): a rig saved with a camera
 * name no record has is flagged from `library_list_unlinked_rigs`, its dialog
 * has no "kept name" pick, and Save sends the picked camera by id.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { Rig } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

/** Rig 1 is linked; "Old Cam rig" saved a camera name that no camera record has. */
function serve() {
  const base = catalog()
  const linked = base.rigs[0] as Rig
  const nameOnly: Rig = { ...structuredClone(linked), equipment: { ...linked.equipment, id: "rig-2", name: "Old Cam rig", camera: "Old Cam", telescope: "Esprit 100" }, filters: { ...linked.filters, equipmentId: "rig-2" } }
  base.rigs = [linked, nameOnly]
  const host = settingsHost(base)
  mockIPC((command, args) => host.handler(command, args))
  return host
}

function renderAt(url: string) {
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={createQueryClient()} />)
  return userEvent.setup()
}

const TITLE = () => m.equipment_unlinked_rig({ rig: "Old Cam rig", parts: "Old Cam" })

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

describe("Settings › Equipment name-only rigs", () => {
  it(
    "flags only the rig whose name matches no record, and Pick opens its dialog without a kept-name option",
    async () => {
      serve()
      const user = renderAt("/settings/equipment")
      const notice = (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement
      expect(screen.getAllByText(/match no equipment record/)).toHaveLength(1)
      await user.click(within(notice).getByRole("button", { name: new RegExp(`^${m.equipment_unlinked_rig_pick()}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_edit_title({ name: "Old Cam rig" }) })
      const camera = within(dialog).getByRole("combobox", { name: m.equipment_camera() })
      expect(camera).not.toHaveTextContent("Old Cam")
      await user.click(camera)
      expect(screen.queryByRole("option", { name: "Old Cam" })).toBeNull()
    },
    TEST_MS,
  )

  it(
    "refuses Save until a saved camera is picked, then sends its id and clears the flag",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const notice = (await screen.findByText(TITLE())).closest<HTMLElement>("[role=status]") as HTMLElement
      await user.click(within(notice).getByRole("button", { name: new RegExp(`^${m.equipment_unlinked_rig_pick()}…?$`) }))
      const dialog = await screen.findByRole("dialog", { name: m.settings_edit_title({ name: "Old Cam rig" }) })
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(host.sent("library_save_equipment")).toEqual([])
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_camera() }))
      await user.click(await screen.findByRole("option", { name: "ASI2600MM" }))
      await user.click(within(dialog).getByRole("combobox", { name: m.equipment_telescope() }))
      await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("library_save_equipment")).toHaveLength(1))
      expect(host.sent("library_save_equipment")[0]?.equipment).toMatchObject({ id: "rig-2", cameraId: "cam-1", telescopeId: "tel-esprit" })
      await waitFor(() => expect(screen.queryByText(TITLE())).toBeNull())
    },
    TEST_MS,
  )
})
