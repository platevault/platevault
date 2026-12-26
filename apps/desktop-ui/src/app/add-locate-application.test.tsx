/**
 * Locate an application from inside another flow (rc.4 F-19): the profile's
 * Edit dialog opens over the caller, whose draft stays, and the save calls
 * `onSaved`. Mounted with the shell's provider, as the app does.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterAll, afterEach, beforeAll, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { AddPrerequisiteProvider, useLocateApplication } from "@/app/add-prerequisite"
import { setLocale } from "@/app/preferences"
import { AddCameraOverlay, AddFilterToRigOverlay, AddLocationOverlay, AddSiteOverlay, LocateApplicationOverlay, ReconnectOverlay } from "@/features/settings/add-overlays"
import { catalog, nativePath, settingsHost } from "@/features/settings/__fixtures__/settings-host"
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

function Caller({ onSaved }: { onSaved: () => void }) {
  const Locate = useLocateApplication()
  const [note, setNote] = useState("")
  return (
    <form>
      <label>
        Note
        <input value={note} onChange={(e) => setNote(e.target.value)} />
      </label>
      {Locate ? <Locate profileId="prof-1" name="PixInsight" onSaved={onSaved} /> : null}
    </form>
  )
}

it("locates an application in an overlay over the caller: the caller's draft stays and the profile is saved", async () => {
  const host = settingsHost(catalog({}))
  host.state.picked = nativePath("/opt/PixInsight/bin/PixInsight")
  mockIPC(host.handler)
  let saved = 0
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AddPrerequisiteProvider controls={CONTROLS}>
        <Caller onSaved={() => (saved += 1)} />
      </AddPrerequisiteProvider>
    </QueryClientProvider>,
  )
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox", { name: "Note" }), "half done")
  const open = `${m.settings_locate_named({ name: "PixInsight" })}…`
  await waitFor(() => expect(screen.getByRole("button", { name: open })).toBeEnabled())
  await user.click(screen.getByRole("button", { name: open }))
  const dialog = await screen.findByRole("dialog", { name: m.settings_edit_title({ name: "PixInsight" }) })
  await user.click(await screen.findByRole("button", { name: m.apps_change_action() }))
  await waitFor(() => expect(screen.getByDisplayValue("/opt/PixInsight/bin/PixInsight")).toBeInTheDocument())
  await user.click(screen.getByRole("button", { name: m.settings_save() }))
  await waitFor(() => expect(host.sent("prepare_profile_update")).toHaveLength(1))
  expect(host.sent("prepare_profile_update")[0]).toMatchObject({ profileId: "prof-1", expectedRevision: 1, input: { executable: nativePath("/opt/PixInsight/bin/PixInsight") } })
  await waitFor(() => expect(dialog).not.toBeInTheDocument())
  expect(saved).toBe(1)
  expect(screen.getByRole("textbox", { name: "Note" })).toHaveValue("half done")
})
