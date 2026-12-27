/**
 * Add a rig from inside New Project (rc.4 F-19): the rig form opens in an
 * overlay over the sheet, the sheet's draft stays, and the saved rig is
 * ticked on return. The shell root supplies the Settings rig form to the
 * picker (app/root.tsx), so this test mounts both, as the app does.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, expect, it } from "vitest"
import type { Equipment, TargetsSearchResult, TargetsSearchResults } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AddRigProvider } from "@/app/add-rig"
import { NewProjectDialog } from "@/features/projects/new-project-dialog"
import { AddRigOverlay } from "@/features/settings/add-rig-overlay"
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

const NGC7000 = { id: "t-ngc7000", designation: "NGC 7000", aliases: [], commonName: "North America Nebula", objectType: "HII", coordinates: null, provenance: { source: "user" as const }, providerId: null }
const SEARCH: TargetsSearchResults = { results: [{ target: NGC7000 as TargetsSearchResult["target"], source: "my_targets", favourite: false, inMyTargets: true, matchedAlias: null }], simbad: { state: "searched" } }

it("adds a rig in an overlay over New Project, keeps the draft, and ticks the new rig on return", async () => {
  let rigs: Equipment[] = []
  mockIPC((command, args) => {
    switch (command) {
      case "library_list_equipment":
        return rigs
      case "library_save_equipment": {
        // As in the library: the camera's model, kind and sensor and the telescope's name come from the records the ids name.
        const request = (args as { equipment: { id: string; name: string; cameraId: string | null; telescopeId: string | null; focalLengthMm: number | null } }).equipment
        const input = { id: request.id, name: request.name, focalLengthMm: request.focalLengthMm, camera: request.cameraId ? "ASI2600MM" : null, telescope: request.telescopeId ? "Esprit 100" : null, colorKind: request.cameraId ? "mono" : null, pixelSizeUm: request.cameraId ? 3.76 : null, sensorWidthPx: request.cameraId ? 6248 : null, sensorHeightPx: request.cameraId ? 4176 : null }
        rigs = [{ ...input, decisionRevision: 1, state: "confirmed", provenance: { source: "user" } } as Equipment]
        return rigs[0]
      }
      case "library_list_rig_filters":
        return rigs.map((equipment) => ({ equipment, filters: { revision: 1, filters: [] }, bands: [], fieldOfView: null }))
      case "library_list_rig_versions":
        return []
      case "library_add_rig_version":
        return (args as { version: unknown }).version
      case "library_list_cameras":
        return [{ id: "cam-1", model: "ASI2600MM", alias: null, colorKind: "mono", pixelSizeUm: 3.76, sensorWidthPx: 6248, sensorHeightPx: 4176 }]
      case "library_list_telescopes":
        return [{ id: "tel-1", name: "Esprit 100", focalLengthMm: 550 }]
      case "library_list_reducers":
      case "goal_template_list":
        return []
      case "targets_search":
        return SEARCH
      case "lookup_provider_get":
        return { settings: { online: true, provider: "sesame" }, revision: 0 }
      default:
        return null
    }
  })
  const root = createRootRoute()
  const router = createRouter({ routeTree: root.addChildren([createRoute({ getParentRoute: () => root, path: "/", component: () => <NewProjectDialog open onOpenChange={() => undefined} /> })]), history: createMemoryHistory({ initialEntries: ["/"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AddRigProvider control={AddRigOverlay}>
        <RouterProvider router={router} />
      </AddRigProvider>
    </QueryClientProvider>,
  )
  const user = userEvent.setup()
  await user.type(await screen.findByRole("textbox", { name: new RegExp(m.newproject_field_name()) }), "Cygnus HOO")
  await user.type(screen.getByRole("combobox", { name: m.project_subjects() }), "NGC")
  await user.click(await screen.findByRole("option", { name: /NGC 7000/ }))
  expect(await screen.findByRole("rowheader", { name: "NGC 7000" })).toBeInTheDocument()

  // One opener: the rig picker's own (FR-046 moved the refusal onto the field, so the line beside Create is gone).
  const add = screen.getByRole("button", { name: new RegExp(`^${m.rigs_add_one()}`) })
  await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
  await user.click(add)
  const overlay = (await screen.findAllByRole("dialog")).find((d) => within(d).queryByRole("textbox", { name: m.equipment_rig_name() })) as HTMLElement
  expect(overlay).toBeDefined()
  await user.type(within(overlay).getByRole("textbox", { name: m.equipment_rig_name() }), "Esprit 100")
  await user.type(within(overlay).getByRole("spinbutton", { name: m.equipment_native_focal_length() }), "550")
  // F-20 + FR-046: a rig is made of saved parts. Save stays available, but with no camera picked it only focuses that field.
  const camera = within(overlay).getByRole("combobox", { name: m.equipment_camera() })
  await user.click(within(overlay).getByRole("button", { name: m.settings_save() }))
  expect(camera).toBeInvalid()
  expect(screen.queryByRole("checkbox", { name: `Esprit 100 · ${m.equipment_mono()}` })).not.toBeInTheDocument()
  await user.click(camera)
  await user.click(await screen.findByRole("option", { name: "ASI2600MM" }))
  await user.click(within(overlay).getByRole("combobox", { name: m.equipment_telescope() }))
  await user.click(await screen.findByRole("option", { name: "Esprit 100" }))
  await user.click(within(overlay).getByRole("button", { name: m.settings_save() }))

  expect(await screen.findByRole("checkbox", { name: `Esprit 100 · ${m.equipment_mono()}` })).toBeChecked()
  expect(screen.getByRole("textbox", { name: new RegExp(m.newproject_field_name()) })).toHaveValue("Cygnus HOO")
  expect(screen.getByRole("rowheader", { name: "NGC 7000" })).toBeInTheDocument()
})
