/**
 * Reconnect a location from inside another flow (rc.4 F-19): the location's
 * Remap flow (folder pick, review, apply) opens over the caller, whose draft
 * stays. Mounted with the shell's provider, as the app does.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterAll, afterEach, beforeAll, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { AddPrerequisiteProvider, useReconnect } from "@/app/add-prerequisite"
import { setLocale } from "@/app/preferences"
import { AddCameraOverlay, AddFilterToRigOverlay, AddLocationOverlay, AddSiteOverlay, LocateApplicationOverlay, ReconnectOverlay } from "@/features/settings/add-overlays"
import { catalog, location, nativePath, settingsHost } from "@/features/settings/__fixtures__/settings-host"
import { formatCount } from "@/lib/format"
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

function Caller() {
  const Reconnect = useReconnect()
  const [note, setNote] = useState("")
  const [click, setClick] = useState(0)
  return (
    <form>
      <label>
        Note
        <input value={note} onChange={(e) => setNote(e.target.value)} />
      </label>
      <button type="button" onClick={() => setClick((n) => n + 1)}>
        Reconnect
      </button>
      {Reconnect && click > 0 ? <Reconnect key={click} locationId="loc-1" /> : null}
    </form>
  )
}

it("reconnects a location in an overlay over the caller: pick, review, remap, and the caller's draft stays", async () => {
  const host = settingsHost(catalog({ locations: [location("loc-1", "Lights", "captures")] }))
  host.state.picked = nativePath("/Volumes/Cold-1/Lights")
  mockIPC(host.handler)
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AddPrerequisiteProvider controls={CONTROLS}>
        <Caller />
      </AddPrerequisiteProvider>
    </QueryClientProvider>,
  )
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox", { name: "Note" }), "half done")
  await user.click(screen.getByRole("button", { name: "Reconnect" }))
  const dialog = await screen.findByRole("dialog", { name: m.location_remap_title({ name: "Lights", path: "/Volumes/Cold-1/Lights" }) })
  expect(host.sent("library_review_remap")).toEqual([{ locationId: "loc-1", proposedPath: nativePath("/Volumes/Cold-1/Lights") }])
  await user.click(within(dialog).getByRole("button", { name: m.location_remap_confirm({ count: 1, frames: formatCount(1) }) }))
  await waitFor(() => expect(host.sent("library_apply_remap")).toHaveLength(1))
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
  expect(screen.getByRole("textbox", { name: "Note" })).toHaveValue("half done")
})
