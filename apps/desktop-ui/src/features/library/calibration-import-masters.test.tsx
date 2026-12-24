/**
 * Calibration › Import masters (CAL-FR-13; astro_plan-4pl69) and the own-copy
 * Trash (CAL-FR-07; astro_plan-07ym9).
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import type { ReactNode } from "react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"
import { OwnCopyTrash } from "./calibration-own-copy"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [], display })
const row = (fileName: string, status: unknown, chooseCamera: unknown[] = []) => ({ path: path(`/in/${fileName}`), fileName, kind: "dark", camera: "ASI", gain: null, offset: null, setTemperatureC: null, exposureSeconds: null, status, chooseCamera, receiving: { usedFor: [], suggestedFor: [], alsoUseFor: [], betterFor: [] } })
const receiver = (sessionId: string, night: string, generation: number) => ({ sessionId, generation, filter: "Ha", night })
const location = (role: string, lifecycle = "active") => ({ location: { id: `loc-${role}`, name: `${role} place`, path: path("/cal"), role, lifecycle, availability: "available" }, failure: null })

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
})

function mount(ui: ReactNode, path = "/calibration") {
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path, component: () => ui, validateSearch: routeSearch })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: [path] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

describe("Import masters", () => {
  it("previews the picked files and imports only the ticked, importable ones into the calibration location", async () => {
    const confirmed: Record<string, unknown>[] = []
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return []
      if (command === "library_list_locations") return [location("captures"), location("calibration")]
      if (command === "calibration_import_masters_pick") return [path("/in/a.fits"), path("/in/b.fits"), path("/in/c.fits")]
      if (command === "calibration_import_masters_preview") return [row("a.fits", { status: "new" }), row("b.fits", { status: "duplicate", masterId: "m1" }), row("c.fits", { status: "new_version", masterId: "m2" })]
      if (command === "calibration_import_masters_confirm") {
        confirmed.push(fields)
        return [{ path: path("/in/a.fits"), outcome: { outcome: "imported", masterId: "m3" } }]
      }
      return null
    })
    mount(<CalibrationPage />)
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_masters()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_choose_files()}`) }))
    // The Duplicate is listed but cannot be ticked; the other two start ticked.
    expect(await screen.findByText(m.calibration_import_status_duplicate())).toBeTruthy()
    await userEvent.click(await screen.findByRole("checkbox", { name: "c.fits" }))
    await userEvent.click(screen.getByRole("button", { name: m.calibration_import_confirm({ count: "1" }) }))
    await waitFor(() => expect(confirmed).toHaveLength(1))
    expect(confirmed[0]!.locationId).toBe("loc-calibration")
    expect((confirmed[0]!.picks as { path: { display: string } }[]).map((p) => p.path.display)).toEqual(["/in/a.fits"])
    expect(await screen.findByText(m.calibration_import_imported({ count: "1" }))).toBeTruthy()
  })

  it("shows gain, offset, temperature and exposure per file, and lists same-named files from two folders", async () => {
    const filled = { ...row("master_dark.xisf", { status: "new" }), gain: 139, offset: 21, setTemperatureC: -10, exposureSeconds: 300 }
    const other = { ...filled, path: path("/other/master_dark.xisf"), gain: 100, setTemperatureC: -15 }
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return []
      if (command === "library_list_locations") return [location("calibration")]
      if (command === "calibration_import_masters_pick") return [path("/in/master_dark.xisf"), path("/other/master_dark.xisf")]
      if (command === "calibration_import_masters_preview") return [filled, other]
      return null
    })
    mount(<CalibrationPage />)
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_masters()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_choose_files()}`) }))
    for (const header of [m.domain_criterion_gain(), m.domain_criterion_offset(), m.domain_criterion_temperature(), m.calibration_key_exposure()]) {
      expect((await screen.findAllByRole("columnheader", { name: header })).length).toBeGreaterThan(0)
    }
    expect(await screen.findByText("139")).toBeTruthy()
    expect(screen.getAllByText("21")).toHaveLength(2)
    expect(screen.getByText("-10 °C")).toBeTruthy()
    expect(screen.getByText("-15 °C")).toBeTruthy()
    expect(screen.getAllByText("300 s")).toHaveLength(2)
  })

  it("names an own-copy refusal, offers the Trash move, and imports the file again once the copy is gone", async () => {
    const file = { encoding: "unix-bytes", payload: [...new TextEncoder().encode("/in/a.fits")], display: "/in/a.fits" }
    const confirms: Record<string, unknown>[] = []
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return []
      if (command === "library_list_locations") return [location("calibration")]
      if (command === "calibration_import_masters_pick") return [file]
      if (command === "calibration_import_masters_preview") return [{ ...row("a.fits", { status: "new" }), path: file }]
      if (command === "calibration_import_masters_confirm") {
        confirms.push(fields)
        return [{ path: file, outcome: confirms.length === 1 ? { outcome: "own_copy", operationId: "op1" } : { outcome: "imported", masterId: "m1" } }]
      }
      if (command === "calibration_review_own_copy_trash") return { operationId: "op1", path: path("/cal/a.fits"), sizeBytes: 2048, sha256: "ab", support: "supported", digest: "d1" }
      if (command === "calibration_trash_own_copy") return { path: path("/cal/a.fits"), result: { outcome: "moved" } }
      return null
    })
    mount(<CalibrationPage />)
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_masters()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_choose_files()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: m.calibration_import_confirm({ count: "1" }) }))
    // The dialog stays open on the refusal and names the file.
    expect(await screen.findByText(m.calibration_import_own_copy({ file: "a.fits" }))).toBeTruthy()
    const trash = new RegExp(`^${m.common_move_to_trash()}`)
    const open = await screen.findByRole("button", { name: trash })
    await waitFor(() => expect(open.getAttribute("aria-disabled")).toBe("false"))
    await userEvent.click(open)
    await userEvent.click(screen.getAllByRole("button", { name: trash }).at(-1)!)
    // Only the refused file is imported again.
    await waitFor(() => expect(confirms).toHaveLength(2))
    expect((confirms[1]!.picks as { path: { display: string } }[]).map((p) => p.path.display)).toEqual(["/in/a.fits"])
    await waitFor(() => expect(screen.queryByText(m.calibration_import_own_copy({ file: "a.fits" }))).toBeNull())
    expect(await screen.findByText(m.calibration_import_imported({ count: "1" }))).toBeTruthy()
  })

  describe("Used for and Better for (J23 S7d, LIB-AC-41)", () => {
    const master = { ...row("MasterDark_2026-09-25.xisf", { status: "new" }), receiving: { usedFor: [], suggestedFor: [], alsoUseFor: [receiver("s0", "2026-09-22", 2)], betterFor: [receiver("s1", "2026-09-24", 3), receiver("s2", "2026-09-26", 4)] } }
    const run = async (reassign: (fields: Record<string, unknown>) => unknown) => {
      mockIPC((command, args) => {
        const fields = (args ?? {}) as Record<string, unknown>
        if (command === "plugin:event|listen") return fields.handler
        if (command === "calibration_list_inputs") return []
        if (command === "library_list_locations") return [location("calibration")]
        if (command === "calibration_import_masters_pick") return [master.path]
        if (command === "calibration_import_masters_preview") return [master]
        if (command === "calibration_import_masters_confirm") return [{ path: master.path, outcome: { outcome: "imported", masterId: "m9" }, masterRevision: 1 }]
        if (command === "calibration_reassign") return reassign(fields)
        return null
      })
      mount(<CalibrationPage />)
      await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_masters()}`) }))
      await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_choose_files()}`) }))
    }

    it("lists no session under Used for, and the sessions it outranks under an unticked Better for choice", async () => {
      const reassigned: Record<string, unknown>[] = []
      await run((fields) => void reassigned.push(fields))
      expect(await screen.findByText(m.import_used_for_none())).toBeTruthy()
      const better = await screen.findByRole("checkbox", { name: m.calibration_import_better_for({ sessions: "Ha · 24 Sep, Ha · 26 Sep" }) })
      expect(better.getAttribute("aria-checked") ?? (better as HTMLInputElement).checked).toMatch(/false/)
      expect(screen.getByRole("checkbox", { name: m.calibration_import_also_use({ sessions: "Ha · 22 Sep" }) })).toBeTruthy()
      // Left unticked, the import changes no pin.
      await userEvent.click(screen.getByRole("button", { name: m.calibration_import_confirm({ count: "1" }) }))
      expect(await screen.findByText(m.calibration_import_imported({ count: "1" }))).toBeTruthy()
      expect(reassigned).toHaveLength(0)
    })

    it("reassigns the ticked sessions at the generation shown, and says so when one changed since", async () => {
      const reassigned: Record<string, unknown>[] = []
      await run((fields) => {
        reassigned.push(fields)
        if (fields.sessionId === "s2") throw { code: "conflict", identity: "s2", scope: null, retry: "review", currentRevision: 5, successors: [], window: null, correction: null, field: null, drift: null, refused: [], identityReason: null, masterRefusal: null }
        return null
      })
      await userEvent.click(await screen.findByRole("checkbox", { name: m.calibration_import_better_for({ sessions: "Ha · 24 Sep, Ha · 26 Sep" }) }))
      await userEvent.click(screen.getByRole("button", { name: m.calibration_import_confirm({ count: "1" }) }))
      await waitFor(() => expect(reassigned).toHaveLength(2))
      expect(reassigned.map((r) => [r.sessionId, r.expectedGeneration, r.input])).toEqual([
        ["s1", 3, { form: "master", masterId: "m9", revision: 1 }],
        ["s2", 4, { form: "master", masterId: "m9", revision: 1 }],
      ])
      expect(await screen.findByText(new RegExp(m.calibration_import_repin_kept()))).toBeTruthy()
    })
  })

  it("keeps Import unavailable while a file waits for its camera", async () => {
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return []
      if (command === "library_list_locations") return [location("calibration")]
      if (command === "calibration_import_masters_pick") return [path("/in/a.fits")]
      if (command === "calibration_import_masters_preview") return [row("a.fits", { status: "new" }, [{ cameraId: "c1", name: "Left" }, { cameraId: "c2", name: "Right" }])]
      return null
    })
    mount(<CalibrationPage />)
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_masters()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.calibration_import_choose_files()}`) }))
    const confirm = await screen.findByRole("button", { name: m.calibration_import_confirm({ count: "1" }) })
    expect(confirm.hasAttribute("disabled") || confirm.getAttribute("aria-disabled") === "true").toBe(true)
  })
})

describe("Own copy Trash", () => {
  const review = (digest: string) => ({ operationId: "op1", path: path("/cal/x.fits"), sizeBytes: 2048, sha256: "ab", support: "supported", digest })

  it("reviews the copy, then trashes it at the digest it read", async () => {
    const trashed: Record<string, unknown>[] = []
    let moved = false
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_review_own_copy_trash") return review("d1")
      if (command === "calibration_trash_own_copy") {
        trashed.push(fields)
        return { path: path("/cal/x.fits"), result: { outcome: "moved" } }
      }
      return null
    })
    mount(<OwnCopyTrash operationId="op1" onTrashed={() => (moved = true)} />, "/own")
    const open = await screen.findByRole("button", { name: m.common_move_to_trash() })
    await waitFor(() => expect(open.hasAttribute("disabled")).toBe(false))
    await userEvent.click(open)
    await userEvent.click(screen.getAllByRole("button", { name: m.common_move_to_trash() }).at(-1)!)
    await waitFor(() => expect(trashed).toEqual([{ operationId: "op1", digest: "d1" }]))
    await waitFor(() => expect(moved).toBe(true))
  })

  it("writes nothing when the review moved since it was shown", async () => {
    let reads = 0
    const trashed: unknown[] = []
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_review_own_copy_trash") return review(++reads === 1 ? "d1" : "d2")
      if (command === "calibration_trash_own_copy") trashed.push(fields)
      return null
    })
    mount(<OwnCopyTrash operationId="op1" onTrashed={() => undefined} />, "/own")
    const open = await screen.findByRole("button", { name: m.common_move_to_trash() })
    await waitFor(() => expect(open.hasAttribute("disabled")).toBe(false))
    await userEvent.click(open)
    await userEvent.click(screen.getAllByRole("button", { name: m.common_move_to_trash() }).at(-1)!)
    await waitFor(() => expect(reads).toBeGreaterThan(1))
    expect(trashed).toHaveLength(0)
  })
})
