/**
 * Calibration › Candidates › Add to calibration library (CAL-FR-06, CAL-FR-07,
 * CAL-AC-08; astro_plan-e7svb, astro_plan-t2yq3): the review, the adoption, the
 * `own_copy` refusal that mounts the reviewed Move to Trash, and the retry.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { textWire } from "@/lib/native-path"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const path = (text: string) => textWire("unix-bytes", text)
const calibrationLocation = { location: { id: "loc-cal", name: "cal place", path: path("/cal"), role: "calibration", lifecycle: "active", availability: "available" }, failure: null }
const fingerprint = { identity: { device: 1, inode: 2 }, sizeBytes: 2048, modifiedNs: "1", contentSha256: null }
const candidate = {
  input: { form: "candidate", assetId: "a1" },
  kind: "dark",
  form: "candidate",
  group: { camera: "ASI" },
  origin: { kind: "location", locationId: "loc-cap", locationName: "captures", relativePath: path("masters/dark.fits") },
}
const detail = { ...candidate, members: [{ memberKey: "k1", quality: "usable", copies: [{ assetId: "a1", locationId: "loc-cap", relativePath: path("masters/dark.fits"), availability: "available", fingerprint, decisionRevision: 7 }] }], excluded: [] }
const review = (id: string) => ({ id, revision: 3, state: "open", source: { relativePath: path("masters/dark.fits"), fingerprint, sha256: "ab12" }, destination: { locationId: "loc-cal", relativePath: path("dark.fits") } })
const ownCopyRefusal = { code: "own_copy", identity: "op1", scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }
const completed = { id: "op2", reviewId: "r2", state: "completed", phase: "registered", error: null, masterId: "m1" }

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

function mount() {
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: ["/calibration"] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
}

async function openDialog() {
  mount()
  await userEvent.click(await screen.findByRole("tab", { name: new RegExp(`^${m.calibration_candidates()}`) }))
  await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.project_output_adopt()}`) }))
  await userEvent.click(await screen.findByRole("button", { name: m.verb_review() }))
  await screen.findByText(m.calibration_adopt_summary({ destination: "dark.fits", sha256: "ab12" }))
}
const confirmAdd = () => userEvent.click(screen.getAllByRole("button", { name: m.project_output_adopt() }).at(-1)!)

describe("Add to calibration library", () => {
  it("reviews the candidate at its current revision, then adopts that review", async () => {
    const reviewed: Record<string, unknown>[] = []
    const adopted: Record<string, unknown>[] = []
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return fields.form === "candidate" ? [candidate] : []
      if (command === "library_list_locations") return [calibrationLocation]
      if (command === "calibration_input") return detail
      if (command === "calibration_review_adoption") {
        reviewed.push(fields)
        return review("r1")
      }
      if (command === "calibration_adopt") {
        adopted.push(fields)
        return completed
      }
      return null
    })
    await openDialog()
    expect(reviewed[0]).toMatchObject({ source: { assetId: "a1", expected: { assetId: "a1", decisionRevision: 7 } }, destination: { locationId: "loc-cal", relativePath: { display: "dark.fits" } } })
    await confirmAdd()
    await waitFor(() => expect(adopted).toEqual([{ reviewId: "r1", expectedRevision: 3 }]))
    expect(await screen.findByText(m.store_saved_added_to_library({ name: "dark.fits" }))).toBeTruthy()
  })

  it("offers Move to Trash for its own copy, then reviews and adopts again once it moved", async () => {
    const calls: string[] = []
    let adoptions = 0
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return fields.form === "candidate" ? [candidate] : []
      if (command === "library_list_locations") return [calibrationLocation]
      if (command === "calibration_input") return detail
      if (command === "calibration_review_adoption") {
        calls.push("review")
        return review(`r${calls.length}`)
      }
      if (command === "calibration_adopt") {
        calls.push("adopt")
        return ++adoptions === 1 ? Promise.reject(ownCopyRefusal) : completed
      }
      if (command === "calibration_review_own_copy_trash") return { operationId: "op1", path: path("/cal/dark.fits"), sizeBytes: 2048, sha256: "ab12", support: "supported", digest: "d1" }
      if (command === "calibration_trash_own_copy") {
        calls.push("trash")
        return { path: path("/cal/dark.fits"), result: { outcome: "moved" } }
      }
      return null
    })
    await openDialog()
    await confirmAdd()
    const open = await screen.findByRole("button", { name: new RegExp(`^${m.common_move_to_trash()}`) })
    await waitFor(() => expect(open.hasAttribute("disabled")).toBe(false))
    await userEvent.click(open)
    await userEvent.click(screen.getAllByRole("button", { name: m.common_move_to_trash() }).at(-1)!)
    await waitFor(() => expect(calls).toEqual(["review", "adopt", "trash", "review", "adopt"]))
    expect(await screen.findByText(m.store_saved_added_to_library({ name: "dark.fits" }))).toBeTruthy()
  })

  it("mounts Move to Trash when the review itself is refused, then re-reviews at a fresh revision and adopts", async () => {
    const calls: string[] = []
    const reviewed: Record<string, unknown>[] = []
    let inputs = 0
    let reviews = 0
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "calibration_list_inputs") return fields.form === "candidate" ? [candidate] : []
      if (command === "library_list_locations") return [calibrationLocation]
      if (command === "calibration_input") {
        // The file's revision moves between the refused review and the retry.
        const decisionRevision = 7 + inputs++
        return { ...detail, members: [{ ...detail.members[0], copies: [{ ...detail.members[0]?.copies[0], decisionRevision }] }] }
      }
      if (command === "calibration_review_adoption") {
        calls.push("review")
        reviewed.push(fields)
        return ++reviews === 1 ? Promise.reject(ownCopyRefusal) : review("r2")
      }
      if (command === "calibration_adopt") {
        calls.push("adopt")
        return completed
      }
      if (command === "calibration_review_own_copy_trash") return { operationId: "op1", path: path("/cal/dark.fits"), sizeBytes: 2048, sha256: "ab12", support: "supported", digest: "d1" }
      if (command === "calibration_trash_own_copy") {
        calls.push("trash")
        return { path: path("/cal/dark.fits"), result: { outcome: "moved" } }
      }
      return null
    })
    mount()
    await userEvent.click(await screen.findByRole("tab", { name: new RegExp(`^${m.calibration_candidates()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: new RegExp(`^${m.project_output_adopt()}`) }))
    await userEvent.click(await screen.findByRole("button", { name: m.verb_review() }))
    expect(await screen.findByText(m.calibration_own_copy())).toBeTruthy()
    const open = await screen.findByRole("button", { name: new RegExp(`^${m.common_move_to_trash()}`) })
    await waitFor(() => expect(open.hasAttribute("disabled")).toBe(false))
    await userEvent.click(open)
    await userEvent.click(screen.getAllByRole("button", { name: m.common_move_to_trash() }).at(-1)!)
    await waitFor(() => expect(calls).toEqual(["review", "trash", "review", "adopt"]))
    expect(reviewed[0]).toMatchObject({ source: { expected: { decisionRevision: 7 } } })
    expect(reviewed[1]).toMatchObject({ source: { expected: { decisionRevision: 8 } } })
    expect(await screen.findByText(m.store_saved_added_to_library({ name: "dark.fits" }))).toBeTruthy()
  })
})
