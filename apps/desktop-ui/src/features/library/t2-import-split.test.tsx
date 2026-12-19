/**
 * Import review's split limits (LIB-FR-24, 064:113): the centre and rotation
 * sliders recalculate the split live through `import_split_preview`, which
 * saves nothing; Apply limits writes them at the review's revision; Cancel or
 * a refused write keeps the last accepted limits; a failed preview can retry.
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ImportOperation_Serialize, ImportSession_Serialize, NativePathWire, SplitLimits } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { importRoute } from "@/routes"
import { Toaster } from "@/test/toaster"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

const session = (first: number, items: number[], framing: number | null, object: string): ImportSession_Serialize => ({
  key: `k-${first}` as ImportSession_Serialize["key"],
  items,
  framing,
  merged: false,
  object,
  filter: "Ha",
  exposureSeconds: 300,
  night: null,
  target: null,
  targetChosen: false,
  recommended: null,
  calibration: [],
})

const TWO = [session(1, [1, 2], 1, "M42"), session(3, [3, 4], 2, "M42")]
const ONE = [session(1, [1, 2, 3, 4], 1, "M42")]

function importOp(over: Partial<ImportOperation_Serialize> = {}): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: null,
    state: "previewed",
    revision: 3,
    items: [],
    destinations: [],
    summary: { ready: 4, imported: 0, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesKept: 0, uncertain: 0 },
    sessions: TWO,
    receiving: [],
    splitLimits: { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 },
    splitOverridden: false,
    createdAt: "2026-10-29T10:00:00Z",
    updatedAt: "2026-10-29T10:00:00Z",
    settledAt: null,
    ...over,
  }
}

function renderReview() {
  const root = createRootRoute({
    component: () => (
      <>
        <Outlet />
        <ImportSheet />
        <Toaster />
      </>
    ),
  })
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/behind", component: () => <h1>behind</h1> }), importRoute(root, () => behind())])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: ["/behind", "/import?import=imp-1&step=review"], initialIndex: 1 }) })
  function behind(): AnyRouter["state"]["resolvedLocation"] {
    return router.state.resolvedLocation
  }
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return userEvent.setup()
}

const conflict = { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: 4, successors: [], window: null, correction: null }
const invalid = { ...conflict, code: "invalid_input", retry: "retry", currentRevision: null }

/** The centre slider's range input, found from its field label: jsdom reads Base UI's visually hidden input as hidden and leaves its name empty. The label may sit in a wrapper (beside its tip), so climb to the nearest ancestor that holds a slider. */
const centre = async () => {
  let field = (await screen.findByText(m.import_split_centre())).parentElement!
  while (!field.querySelector('input[type="range"]')) field = field.parentElement!
  return within(field).getByRole("slider", { hidden: true })
}
const sessionRows = async () => within(await screen.findByRole("table", { name: m.import_review_sessions() })).getAllByRole("row").slice(1)
/** One step right on the centre slider: 5′ to 5.5′. */
const nudgeCentre = async () => fireEvent.keyDown(await centre(), { key: "ArrowRight" })

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Import review split limits (LIB-FR-24)", () => {
  it("recalculates the sessions live from the preview and writes nothing", async () => {
    const calls: { command: string; args: unknown }[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp()
      calls.push({ command, args })
      if (command === "import_split_preview") return ONE
      return null
    })
    renderReview()
    expect(await sessionRows()).toHaveLength(2)
    expect(await centre()).toHaveAttribute("aria-valuetext", m.import_split_arcmin({ count: 5, value: "5" }))
    expect(screen.getByText(m.import_split_settings_in_use())).toBeInTheDocument()
    await nudgeCentre()
    await waitFor(async () => expect(await sessionRows()).toHaveLength(1))
    expect(screen.getByText(m.import_split_not_applied())).toBeInTheDocument()
    expect(calls.filter((c) => c.command === "import_split_preview").at(-1)?.args).toEqual({ id: "imp-1", limits: { maxCentreOffsetArcmin: 5.5, maxRotationDeg: 5 } })
    expect(calls.some((c) => c.command === "import_set_split_limits")).toBe(false)
    // A preview's sessions take no session choice until the limits apply.
    expect(screen.queryByRole("checkbox", { name: /M42/ })).not.toBeInTheDocument()
  })

  it("applies the limits at the review's revision", async () => {
    let applied: SplitLimits | null = null
    const sets: unknown[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return applied ? importOp({ revision: 4, sessions: ONE, splitLimits: applied, splitOverridden: true }) : importOp()
      if (command === "import_split_preview") return ONE
      if (command === "import_set_split_limits") {
        sets.push(args)
        applied = (args as { limits: SplitLimits }).limits
        return importOp({ revision: 4, sessions: ONE, splitLimits: applied, splitOverridden: true })
      }
      return null
    })
    const user = renderReview()
    await nudgeCentre()
    await waitFor(async () => expect(await sessionRows()).toHaveLength(1))
    await user.click(await screen.findByRole("button", { name: m.import_split_apply() }))
    expect(sets).toEqual([{ id: "imp-1", expectedRevision: 3, limits: { maxCentreOffsetArcmin: 5.5, maxRotationDeg: 5 } }])
    expect(await screen.findByRole("button", { name: m.import_split_use_settings() })).toBeInTheDocument()
    expect(screen.queryByText(m.import_split_not_applied())).not.toBeInTheDocument()
    expect(await centre()).toHaveAttribute("aria-valuetext", m.import_split_arcmin({ count: 5.5, value: "5.5" }))
  })

  it("keeps the accepted limits on a refused write and on Cancel", async () => {
    let reads = 0
    mockIPC((command) => {
      if (command === "import_status") {
        reads += 1
        return importOp({ revision: reads === 1 ? 3 : 4 })
      }
      if (command === "import_split_preview") return ONE
      if (command === "import_set_split_limits") throw conflict
      return null
    })
    const user = renderReview()
    await nudgeCentre()
    await waitFor(async () => expect(await sessionRows()).toHaveLength(1))
    await user.click(await screen.findByRole("button", { name: m.import_split_apply() }))
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    await waitFor(() => expect(reads).toBeGreaterThan(1))
    // The draft stays for another try; the import's own limits did not change.
    const apply = await screen.findByRole("button", { name: m.import_split_apply() })
    // The sheet has its own Cancel; this one sits beside Apply limits.
    await user.click(within(apply.parentElement!.parentElement!).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(async () => expect(await sessionRows()).toHaveLength(2))
    expect(await centre()).toHaveAttribute("aria-valuetext", m.import_split_arcmin({ count: 5, value: "5" }))
    expect(screen.getByText(m.import_split_settings_in_use())).toBeInTheDocument()
  })

  it("names a failed preview and retries it", async () => {
    let previews = 0
    mockIPC((command) => {
      if (command === "import_status") return importOp()
      if (command === "import_split_preview") {
        previews += 1
        if (previews === 1) throw invalid
        return ONE
      }
      return null
    })
    const user = renderReview()
    await nudgeCentre()
    const alert = await screen.findByRole("alert")
    expect(alert).toHaveTextContent(m.action_failure_invalid_input())
    await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
    await waitFor(async () => expect(await sessionRows()).toHaveLength(1))
    expect(screen.queryByRole("alert")).not.toBeInTheDocument()
  })

  it("returns an import with its own limits to the Settings default", async () => {
    const sets: unknown[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp({ splitLimits: { maxCentreOffsetArcmin: 12, maxRotationDeg: 3 }, splitOverridden: true })
      if (command === "import_use_settings_split") {
        sets.push(args)
        return null
      }
      return null
    })
    const user = renderReview()
    expect(await centre()).toHaveAttribute("aria-valuetext", m.import_split_arcmin({ count: 12, value: "12" }))
    await user.click(await screen.findByRole("button", { name: m.import_split_use_settings() }))
    expect(sets).toEqual([{ id: "imp-1", expectedRevision: 3 }])
  })

  /** An import with its own limits, answering as the library does: Use Settings keeps the limits it dropped under a token, and Undo restores them only at the revision it left. */
  function ownLimitsHost() {
    const own = { maxCentreOffsetArcmin: 12, maxRotationDeg: 3 }
    const held = { revision: 3, limits: own as typeof own | null }
    const sets: unknown[] = []
    const undos: unknown[] = []
    let kept: { after: number; limits: typeof own | null } | null = null
    const token = { id: "00000000-0000-4000-8000-000000000003", store: "library", entity: "import/imp-1", afterVersion: 4 }
    mockIPC((command, args) => {
      if (command === "import_status") return held.limits ? importOp({ revision: held.revision, splitLimits: held.limits, splitOverridden: true }) : importOp({ revision: held.revision })
      if (command === "import_use_settings_split") {
        sets.push(args)
        if ((args as { expectedRevision: number }).expectedRevision !== held.revision) throw conflict
        kept = { after: held.revision + 1, limits: held.limits }
        held.revision += 1
        held.limits = null
        return token
      }
      if (command === "library_undo") {
        undos.push(args)
        const entry = kept
        kept = null
        if (!entry || entry.after !== held.revision) throw conflict
        held.revision += 1
        held.limits = entry.limits
        return null
      }
      return null
    })
    return { sets, undos, held, own, token }
  }

  it("Undo of Use Settings sends only the token, and the import's own limits come back", async () => {
    const { sets, undos, held, own, token } = ownLimitsHost()
    const user = renderReview()
    await user.click(await screen.findByRole("button", { name: m.import_split_use_settings() }))
    expect(await screen.findByText(m.import_split_settings_notice())).toBeInTheDocument()
    await user.click(await screen.findByRole("button", { name: m.wrapup_undo() }))
    await waitFor(() => expect(undos).toEqual([{ token }]))
    expect(sets).toEqual([{ id: "imp-1", expectedRevision: 3 }])
    expect(held.limits).toEqual(own)
  })

  it("Undo of Use Settings refuses after the import changed since, and writes nothing", async () => {
    const { sets, held } = ownLimitsHost()
    const user = renderReview()
    await user.click(await screen.findByRole("button", { name: m.import_split_use_settings() }))
    const undo = await screen.findByRole("button", { name: m.wrapup_undo() })
    // The limits were saved from another window after Use Settings.
    held.revision += 1
    held.limits = { maxCentreOffsetArcmin: 9, maxRotationDeg: 9 }
    await user.click(undo)
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(held.limits).toEqual({ maxCentreOffsetArcmin: 9, maxRotationDeg: 9 })
    expect(sets).toHaveLength(1)
  })

  it("keeps Apply unavailable until the preview for the current limits has returned", async () => {
    let release: (v: ImportSession_Serialize[]) => void = () => {}
    mockIPC((command) => {
      if (command === "import_status") return importOp()
      if (command === "import_split_preview") return new Promise((resolve) => (release = resolve))
      return null
    })
    renderReview()
    await nudgeCentre()
    const apply = await screen.findByRole("button", { name: new RegExp(m.import_split_apply()) })
    expect(apply).toHaveAttribute("aria-disabled", "true")
    await waitFor(() => expect(release).not.toBe(undefined))
    await new Promise((r) => setTimeout(r, 400))
    expect(screen.getByRole("button", { name: new RegExp(m.import_split_apply()) })).toHaveAttribute("aria-disabled", "true")
    release(ONE)
    await waitFor(async () => expect(await sessionRows()).toHaveLength(1))
    expect(screen.getByRole("button", { name: m.import_split_apply() })).not.toHaveAttribute("aria-disabled", "true")
  })

  it("keeps Apply unavailable after a failed preview", async () => {
    mockIPC((command) => {
      if (command === "import_status") return importOp()
      if (command === "import_split_preview") throw invalid
      return null
    })
    renderReview()
    await nudgeCentre()
    await screen.findByRole("alert")
    expect(screen.getByRole("button", { name: new RegExp(m.import_split_apply()) })).toHaveAttribute("aria-disabled", "true")
  })

  it("previews only the last value of a burst of slider presses", async () => {
    const previews: unknown[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp()
      if (command === "import_split_preview") {
        previews.push(args)
        return ONE
      }
      return null
    })
    renderReview()
    for (let i = 0; i < 6; i++) await nudgeCentre()
    await waitFor(() => expect(previews).toHaveLength(1))
    await new Promise((r) => setTimeout(r, 400))
    expect(previews).toEqual([{ id: "imp-1", limits: { maxCentreOffsetArcmin: 8, maxRotationDeg: 5 } }])
  })

  it("shows the reply for the current limits when an older reply arrives last", async () => {
    const held: ((v: ImportSession_Serialize[]) => void)[] = []
    mockIPC((command) => {
      if (command === "import_status") return importOp()
      if (command === "import_split_preview") return new Promise((resolve) => held.push(resolve))
      return null
    })
    renderReview()
    await nudgeCentre()
    await waitFor(() => expect(held).toHaveLength(1))
    await nudgeCentre()
    await waitFor(() => expect(held).toHaveLength(2))
    held[1]!(ONE)
    await waitFor(async () => expect(await sessionRows()).toHaveLength(1))
    held[0]!([...TWO, session(5, [5], 3, "M42")])
    await new Promise((r) => setTimeout(r, 100))
    expect(await sessionRows()).toHaveLength(1)
  })

  it("starts the centre slider above 0′, which core rejects", async () => {
    mockIPC((command) => (command === "import_status" ? importOp() : null))
    renderReview()
    // Core: `SplitLimits::validate` requires a centre offset in (0, 10800) arcminutes.
    expect(await centre()).toHaveAttribute("min", "0.5")
  })
})

describe("Import review Files batch (J11 S2)", () => {
  it("types several selected files with one Type as, chaining revisions", async () => {
    const item = (seq: number) => ({ seq, relativePath: encode(`f${seq}.fits`), classification: "unclassified", userType: null, excluded: false, phase: "unclassified", sizeBytes: 10, block: null, duplicate: null, destinationPath: null, omitted: [] }) as unknown as ImportOperation_Serialize["items"][number]
    const sets: { expectedRevision: number; seq: number; frameType: string }[] = []
    mockIPC((command, args) => {
      if (command === "import_status") return importOp({ items: [item(1), item(2)], sessions: [] })
      if (command === "import_set_type") {
        sets.push(args as (typeof sets)[number])
        return importOp({ revision: 3 + sets.length })
      }
      return null
    })
    const user = renderReview()
    const table = await screen.findByRole("table", { name: m.import_column_files() })
    await user.click(within(table).getByRole("checkbox", { name: /f1\.fits/ }))
    await user.click(within(table).getByRole("checkbox", { name: /f2\.fits/ }))
    await user.click(await screen.findByRole("button", { name: m.common_more() }))
    await user.click(await screen.findByRole("menuitem", { name: m.import_type_as() }))
    fireEvent.click(await screen.findByRole("menuitem", { name: m.import_type_dark() }))
    await waitFor(() => expect(sets).toHaveLength(2))
    expect(sets.map((s) => [s.seq, s.expectedRevision, s.frameType])).toEqual([[1, 3, "dark"], [2, 4, "dark"]])
  })
})
