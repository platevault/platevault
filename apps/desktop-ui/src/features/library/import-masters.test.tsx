/**
 * Import masters (CAL-FR-13, CAL-AC-15): the preview names New, New version of a
 * master and Duplicate with the headers read; nothing is imported until
 * Confirm, which sends only the files that can be imported.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { ImportMasters, importSummary } from "./import-masters"

const path = (display: string) => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const row = (name: string, status: unknown, over: Record<string, unknown> = {}) => ({
  path: path(`/cal/${name}`),
  fileName: name,
  kind: "dark",
  camera: "ASI2600MM",
  gain: 100,
  offset: 50,
  setTemperatureC: 0,
  exposureSeconds: 300,
  status,
  chooseCamera: [],
  ...over,
})
const libraryError = { code: "persistence_failure", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] }
const location = { location: { id: "loc-1", name: "Calibration", role: "calibration", lifecycle: "active" } }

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

interface World {
  picked?: string[]
  rows?: (picks: { path: { display: string }; cameraId?: string | null }[]) => unknown[]
  previewFails?: boolean
  confirmFails?: boolean
  confirmed?: (picks: unknown[]) => unknown[]
  locations?: unknown[]
}

function Host({ names }: { names: ReadonlyMap<string, string> }) {
  const [open, setOpen] = useState(true)
  return <ImportMasters open={open} onOpenChange={setOpen} names={names} />
}

function start(calls: Record<string, unknown>[], world: World) {
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "library_list_locations") return world.locations ?? [location]
    if (command === "calibration_import_masters_pick") return (world.picked ?? []).map(path)
    if (command === "calibration_import_masters_preview") {
      calls.push({ command, ...fields })
      return world.previewFails ? Promise.reject(libraryError) : world.rows?.(fields.picks as never) ?? []
    }
    if (command === "calibration_import_masters_confirm") {
      calls.push({ command, ...fields })
      if (world.confirmFails) return Promise.reject(libraryError)
      return world.confirmed?.(fields.picks as unknown[]) ?? []
    }
    return null
  })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <Host names={new Map([["b", "Bias master"]])} />
    </QueryClientProvider>,
  )
}

const three = () => [row("dark-new.fits", { status: "new" }), row("dark-copy.fits", { status: "duplicate", masterId: "a" }), row("bias.fits", { status: "new_version", masterId: "b" }, { kind: "bias", setTemperatureC: null, exposureSeconds: 0 })]
const choose = async () => userEvent.click(await screen.findByRole("button", { name: m.calibration_import_choose_files() }))
const confirmButton = (count: number) => screen.findByRole("button", { name: m.calibration_import_confirm({ count }) })
const off = (button: HTMLElement) => button.hasAttribute("disabled") || button.getAttribute("aria-disabled") === "true"

describe("Import masters", () => {
  it("previews New, Duplicate and New version of B with the headers read, and imports nothing yet", async () => {
    const calls: Record<string, unknown>[] = []
    start(calls, { picked: ["/cal/dark-new.fits", "/cal/dark-copy.fits", "/cal/bias.fits"], rows: three })
    await choose()
    const fresh = await screen.findByRole("row", { name: /dark-new/ })
    expect(within(fresh).getByText(m.calibration_import_new())).toBeInTheDocument()
    expect(within(fresh).getByText("100 · 50")).toBeInTheDocument()
    expect(within(fresh).getByText("0 °C")).toBeInTheDocument()
    expect(within(fresh).getByText("300 s")).toBeInTheDocument()
    expect(within(screen.getByRole("row", { name: /dark-copy/ })).getByText(m.calibration_import_duplicate())).toBeInTheDocument()
    expect(within(screen.getByRole("row", { name: /bias/ })).getByText(m.flow_match_version_of({ master: "Bias master" }))).toBeInTheDocument()
    expect(calls.map((c) => c.command)).toEqual(["calibration_import_masters_preview"])
  })

  it("sends only the importable files on Confirm: a Duplicate and a non-master are refused before the library", async () => {
    const calls: Record<string, unknown>[] = []
    const rows = () => [...three(), row("light.fits", { status: "not_master", reason: "raw_frame" }, { kind: null })]
    start(calls, { picked: ["/cal/dark-new.fits", "/cal/dark-copy.fits", "/cal/bias.fits", "/cal/light.fits"], rows, confirmed: (picks) => (picks as unknown[]).map((p) => ({ path: (p as { path: unknown }).path, outcome: { outcome: "imported", masterId: "x" } })) })
    await choose()
    const confirm = await confirmButton(2)
    expect(screen.getByText(m.store_cal_not_a_master())).toBeInTheDocument()
    await userEvent.click(confirm)
    await waitFor(() => expect(calls.at(-1)?.command).toBe("calibration_import_masters_confirm"))
    const sent = (calls.at(-1)?.picks as { path: { display: string } }[]).map((p) => p.path.display)
    expect(sent).toEqual(["/cal/dark-new.fits", "/cal/bias.fits"])
    expect(calls.at(-1)).toMatchObject({ locationId: "loc-1" })
    // A successful confirm closes the dialog.
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
  })

  it("keeps Confirm off when every file is a Duplicate", async () => {
    start([], { picked: ["a"], rows: () => [row("copy.fits", { status: "duplicate", masterId: "a" })] })
    await choose()
    expect(off(await confirmButton(0))).toBe(true)
  })

  it("keeps Confirm off without a Calibration location", async () => {
    start([], { picked: ["a"], rows: three, locations: [] })
    await choose()
    expect(off(await confirmButton(2))).toBe(true)
  })

  it("asks which camera a file belongs to, and previews it again with the choice", async () => {
    const calls: Record<string, unknown>[] = []
    const ask = (picks: { cameraId?: string | null }[]) => [row("dark.fits", { status: "new" }, { camera: null, chooseCamera: picks[0]?.cameraId ? [] : [{ cameraId: "c1", name: "Main" }, { cameraId: "c2", name: "Guide" }] })]
    start(calls, { picked: ["a"], rows: ask })
    await choose()
    expect(off(await confirmButton(1))).toBe(true)
    await userEvent.click(screen.getByRole("combobox", { name: m.calibration_import_camera_of({ file: "dark.fits" }) }))
    await userEvent.click(await screen.findByRole("option", { name: "Guide" }))
    await waitFor(() => expect(calls.filter((c) => c.command === "calibration_import_masters_preview")).toHaveLength(2))
    expect(calls.at(-1)).toMatchObject({ picks: [{ cameraId: "c2" }] })
  })

  it("leaves the dialog empty when the native dialog is cancelled, and closes on Cancel without importing", async () => {
    const calls: Record<string, unknown>[] = []
    start(calls, { picked: [] })
    await choose()
    expect(screen.getByText(m.calibration_import_intro())).toBeInTheDocument()
    await userEvent.click(screen.getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    expect(calls).toEqual([])
  })

  it("shows a failed preview as an error with no rows", async () => {
    start([], { picked: ["a"], previewFails: true })
    await choose()
    expect(await screen.findByRole("alert")).toBeInTheDocument()
    expect(screen.queryByRole("row", { name: /dark/ })).not.toBeInTheDocument()
  })

  it("keeps the dialog and the preview open when Confirm fails, ready to Retry", async () => {
    const calls: Record<string, unknown>[] = []
    start(calls, { picked: ["a"], rows: three, confirmFails: true })
    await choose()
    await userEvent.click(await confirmButton(2))
    expect(await screen.findByRole("alert")).toBeInTheDocument()
    expect(screen.getByRole("dialog")).toBeInTheDocument()
    expect(screen.getByRole("row", { name: /dark-new/ })).toBeInTheDocument()
  })
})

describe("importSummary", () => {
  const result = (outcome: unknown) => ({ path: path("/cal/x.fits"), outcome }) as never
  it("counts what the library imported and what it refused, from its own outcomes", () => {
    expect(importSummary(m, [result({ outcome: "imported", masterId: "a" }), result({ outcome: "imported_version", masterId: "b", of: "a" })])).toBe(m.calibration_masters_imported({ count: 2 }))
    expect(importSummary(m, [result({ outcome: "imported", masterId: "a" }), result({ outcome: "failed", message: "x" })])).toBe(m.calibration_import_partly({ imported: 1, refused: 1 }))
    // A Duplicate found at Confirm is skipped, not a failure.
    expect(importSummary(m, [result({ outcome: "imported", masterId: "a" }), result({ outcome: "skipped_duplicate", masterId: "a" })])).toBe(m.calibration_masters_imported({ count: 1 }))
    expect(importSummary(m, [result({ outcome: "camera_needed" })])).toBe(m.calibration_import_none_imported())
  })
})
