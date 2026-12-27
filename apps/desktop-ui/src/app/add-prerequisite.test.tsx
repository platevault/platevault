/**
 * Add a camera or a site from inside another flow (rc.4 F-19): the Settings
 * form opens in an overlay over the caller, the caller's draft stays, and the
 * caller hears `onSaved`. Mounted the way the app does, with the shell's
 * provider (app/root.tsx) and a caller that holds a draft of its own.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterAll, afterEach, beforeAll, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { AddPrerequisiteProvider, type AddPrerequisiteKind, useAddFilter, useAddPrerequisite } from "@/app/add-prerequisite"
import { setLocale } from "@/app/preferences"
import { AddCameraOverlay, AddFilterToRigOverlay, AddLocationOverlay, AddSiteOverlay, LocateApplicationOverlay, ReconnectOverlay } from "@/features/settings/add-overlays"
import { m } from "@/lib/i18n"

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

const CONTROLS = { camera: AddCameraOverlay, location: AddLocationOverlay, site: AddSiteOverlay, filter: AddFilterToRigOverlay, reconnect: ReconnectOverlay, application: LocateApplicationOverlay }

/** A caller with a draft: a text box, and the control under test beside it. */
function Caller({ kind, onSaved }: { kind: AddPrerequisiteKind; onSaved: () => void }) {
  const Add = useAddPrerequisite(kind)
  const [note, setNote] = useState("")
  return (
    <form>
      <label>
        Note
        <input value={note} onChange={(e) => setNote(e.target.value)} />
      </label>
      {Add ? <Add onSaved={onSaved} /> : null}
    </form>
  )
}

it("offers nothing where the shell supplies no control", () => {
  render(<Caller kind="camera" onSaved={() => undefined} />)
  expect(screen.queryByRole("button", { name: new RegExp(`^${m.equipment_add_camera()}`) })).toBeNull()
})

it("adds a camera in an overlay, keeps the caller's draft, and tells the caller it was saved", async () => {
  mockIPC((command) => {
    if (command === "library_save_camera") return { id: "cam-1", revision: 1 }
    if (command === "library_list_cameras") return []
    return null
  })
  const saved = vi.fn()
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AddPrerequisiteProvider controls={CONTROLS}>
        <Caller kind="camera" onSaved={saved} />
      </AddPrerequisiteProvider>
    </QueryClientProvider>,
  )
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox", { name: "Note" }), "half done")
  await user.click(screen.getByRole("button", { name: new RegExp(`^${m.equipment_add_camera()}`) }))
  const overlay = await screen.findByRole("dialog")
  await user.type(within(overlay).getByRole("textbox", { name: m.equipment_camera() }), "ASI2600MM")
  await user.type(within(overlay).getByRole("spinbutton", { name: m.equipment_pixel_size() }), "3.76")
  await user.type(within(overlay).getByRole("spinbutton", { name: m.equipment_sensor_width() }), "6248")
  await user.type(within(overlay).getByRole("spinbutton", { name: m.equipment_sensor_height() }), "4176")
  await user.click(within(overlay).getByRole("button", { name: m.settings_save() }))
  await waitFor(() => expect(saved).toHaveBeenCalledTimes(1))
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  expect(screen.getByRole("textbox", { name: "Note" })).toHaveValue("half done")
})

it("does not tell the caller when the overlay is closed without saving", async () => {
  mockIPC(() => null)
  const saved = vi.fn()
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AddPrerequisiteProvider controls={CONTROLS}>
        <Caller kind="camera" onSaved={saved} />
      </AddPrerequisiteProvider>
    </QueryClientProvider>,
  )
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox", { name: "Note" }), "half done")
  await user.click(screen.getByRole("button", { name: new RegExp(`^${m.equipment_add_camera()}`) }))
  await screen.findByRole("dialog")
  await user.keyboard("{Escape}")
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  expect(saved).not.toHaveBeenCalled()
  expect(screen.getByRole("textbox", { name: "Note" })).toHaveValue("half done")
})

it("adds an unknown filter to its rig in an overlay, keeps the caller's draft, and tells the caller it was saved", async () => {
  const rig = { equipment: { id: "rig-1", name: "RedCat 51" }, filters: { revision: 2, filters: [] }, bands: [], fieldOfView: null }
  const sent: unknown[] = []
  mockIPC((command, args) => {
    if (command === "library_list_rig_filters") return [rig]
    if (command === "library_list_built_in_filters") return [{ name: "Ha", seededAliases: ["ha", "halpha"], userAliases: [] }]
    if (command === "rig_filters_save") {
      sent.push(args)
      return { ok: true, value: null }
    }
    return null
  })
  const saved = vi.fn()
  function FilterCaller() {
    const Add = useAddFilter()
    const [note, setNote] = useState("")
    return (
      <form>
        <label>
          Note
          <input value={note} onChange={(e) => setNote(e.target.value)} />
        </label>
        {Add ? <Add rigId="rig-1" value="Halpha" onSaved={saved} /> : null}
      </form>
    )
  }
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AddPrerequisiteProvider controls={CONTROLS}>
        <FilterCaller />
      </AddPrerequisiteProvider>
    </QueryClientProvider>,
  )
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox", { name: "Note" }), "half done")
  await user.click(await screen.findByRole("button", { name: new RegExp(`^${m.equipment_add_value_to_rig({ value: "Halpha", rig: "RedCat 51" })}`) }))
  const overlay = await screen.findByRole("dialog")
  await user.click(within(overlay).getByRole("button", { name: m.settings_save() }))
  await waitFor(() => expect(saved).toHaveBeenCalledTimes(1))
  expect(sent).toHaveLength(1)
  expect(screen.getByRole("textbox", { name: "Note" })).toHaveValue("half done")
})
