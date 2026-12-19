/**
 * LIB-FR-24, #2407 r12 ruling 3: a review answer the catalog refused to
 * write is a settled outcome. The settled import shows it on its own row:
 * the typed reason as its label, the catalog's text in its hover, and a
 * Retry of that answer alone.
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ImportAnswerRefusal, ImportItem, ImportOperation_Serialize, NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { importRoute } from "@/routes"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

const REASON = "error returned from database: (code: 1811) refused"

const refusal: ImportAnswerRefusal = { answerSeq: 4, sessionId: "ses-1", kind: "flat", code: "persistence_failure", reason: REASON, retry: true }

/** An older answer's refusal a later answer outranks: history, with no Retry. */
const outranked: ImportAnswerRefusal = { ...refusal, answerSeq: 2, retry: false }

const light = (seq: number, refusals: ImportAnswerRefusal[]): ImportItem =>
  ({
    seq,
    sourcePath: encode(`/Volumes/Card-1/ha_00${String(seq)}.fits`),
    relativePath: encode(`ha_00${String(seq)}.fits`),
    sizeBytes: 10,
    sha256: null,
    imageType: "Light",
    classification: "light",
    userType: null,
    excluded: false,
    role: "captures",
    destinationLocationId: null,
    destinationPath: null,
    fallbacks: [],
    rig: null,
    unknownFilter: null,
    phase: "copied",
    duplicate: null,
    block: null,
    reason: null,
    landed: true,
    indexed: true,
    calibrationChoice: [],
    repinOptIns: [],
    answerRefusals: refusals,
  }) as unknown as ImportItem

function settled(refusals: ImportAnswerRefusal[]): ImportOperation_Serialize {
  return {
    id: "imp-1",
    sourceId: null,
    sourcePath: encode("/Volumes/Card-1"),
    sourceAvailability: "available",
    mode: "copy",
    state: "settled",
    revision: 7,
    // Both lights carry the one answer: it shows once.
    items: [light(1, refusals), light(2, refusals)],
    destinations: [],
    summary: { ready: 0, imported: 2, duplicates: 0, unclassified: 0, settling: 0, blocked: 0, excluded: 0, pending: 0, failed: 0, failedVerification: 0, sourcesTrashed: 0, sourcesLeft: 0, sourcesKept: 0, uncertain: 0 },
    sessions: [],
    splitLimits: { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 },
    splitOverridden: false,
    createdAt: "2026-12-18T10:00:00Z",
    updatedAt: "2026-12-18T10:00:00Z",
    settledAt: "2026-12-18T10:05:00Z",
  } as unknown as ImportOperation_Serialize
}

function renderRun() {
  const root = createRootRoute({
    component: () => (
      <>
        <Outlet />
        <ImportSheet />
      </>
    ),
  })
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/behind", component: () => <h1>behind</h1> }), importRoute(root, () => behind())])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: ["/behind", "/import?import=imp-1&step=run"], initialIndex: 1 }) })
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

/** Serves `import_status` from `current()` and records every other library call; the retry swaps in `after`. */
function serve(after: ImportAnswerRefusal[]) {
  let refusals = [refusal]
  const calls: { command: string; args: unknown }[] = []
  mockIPC((command, args) => {
    if (command === "import_status") return settled(refusals)
    if (command.startsWith("plugin:event|")) return command === "plugin:event|listen" ? (args as { handler: number }).handler : null
    calls.push({ command, args })
    if (command === "import_retry_answer") {
      refusals = after
      return settled(refusals)
    }
    return null
  })
  return calls
}

const table = () => screen.findByRole("table", { name: m.import_refused_answers() })

afterEach(() => {
  cleanup()
  clearMocks()
})

describe("a refused answer on a settled import", () => {
  it("shows once, with its typed reason and the catalog's text in its hover", async () => {
    serve([refusal])
    renderRun()
    const rows = within(await table()).getAllByRole("row").slice(1)
    expect(rows).toHaveLength(1)
    const row = rows[0]!
    expect(within(row).getByText("ha_001.fits")).toBeInTheDocument()
    expect(within(row).getByText(m.calibration_kind_flat())).toBeInTheDocument()
    const label = m.action_failure_persistence_failure()
    expect(within(row).getByText(label)).toBeInTheDocument()
    expect(within(row).getByRole("note", { name: m.info_tip_name({ label, tip: REASON }) })).toBeInTheDocument()
  })

  it("Retry writes that answer alone, and a success clears its row", async () => {
    const calls = serve([])
    const user = renderRun()
    await user.click(within(await table()).getByRole("button", { name: new RegExp(`^${m.verb_retry()}`) }))
    await waitFor(() => expect(calls).toEqual([{ command: "import_retry_answer", args: { id: "imp-1", answerSeq: 4 } }]))
    await waitFor(() => expect(screen.queryByRole("table", { name: m.import_refused_answers() })).not.toBeInTheDocument())
  })

  it("a refusal again keeps its one row", async () => {
    const calls = serve([refusal])
    const user = renderRun()
    await user.click(within(await table()).getByRole("button", { name: new RegExp(`^${m.verb_retry()}`) }))
    await waitFor(() => expect(calls.map((c) => c.command)).toEqual(["import_retry_answer"]))
    const rows = within(await table()).getAllByRole("row").slice(1)
    expect(rows).toHaveLength(1)
    expect(within(rows[0]!).getByText(m.action_failure_persistence_failure())).toBeInTheDocument()
  })

  it("an outranked refusal shows with no Retry", async () => {
    mockIPC((command, args) => {
      if (command === "import_status") return settled([outranked])
      return command === "plugin:event|listen" ? (args as { handler: number }).handler : null
    })
    renderRun()
    const rows = within(await table()).getAllByRole("row").slice(1)
    expect(rows).toHaveLength(1)
    expect(within(rows[0]!).getByText(m.action_failure_persistence_failure())).toBeInTheDocument()
    expect(within(rows[0]!).queryByRole("button", { name: new RegExp(`^${m.verb_retry()}`) })).not.toBeInTheDocument()
  })

  it("shows nothing when no answer was refused", async () => {
    mockIPC((command, args) => {
      if (command === "import_status") return settled([])
      return command === "plugin:event|listen" ? (args as { handler: number }).handler : null
    })
    renderRun()
    await screen.findAllByText(m.import_column_files())
    expect(screen.queryByRole("table", { name: m.import_refused_answers() })).not.toBeInTheDocument()
  })
})
