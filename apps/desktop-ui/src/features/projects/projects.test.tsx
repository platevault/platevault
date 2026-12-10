/**
 * The Project area against the library IPC as the webview sees it: every
 * answer comes from a mocked `__TAURI_INTERNALS__` host, so these cover the
 * consumer-visible contract (what the user sees for a stale basis, a
 * cancelled Apply, a missing archive destination), not the library itself.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, ApplyReport_Serialize, ApplyStatus_Serialize, NativePathWire, ProjectInputs_Serialize, ProjectSummary, WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { applyPreviewQuery, inputsQuery } from "./queries"
import { resetApplyRuns, startApply } from "./apply-run"
import { applyBlocker, stopText } from "./apply-words"
import { outputName } from "./output-tab"
import { wrapUpItemUnavailable } from "./wrap-up"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const HEADER: ProjectSummary = { id: PROJECT, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

function preview(over: Partial<ApplyPreview_Serialize> = {}): ApplyPreview_Serialize {
  return {
    projectId: PROJECT,
    desiredRevision: 4,
    appliedGeneration: null,
    basisDigest: "digest-a",
    projectFolder: path("/p/Cygnus HOO"),
    mode: "symlinks",
    entries: [],
    footprint: { frames: 0, bytes: 0, cloned: 0 },
    foreign: [],
    changedCopies: [],
    leftovers: [],
    darkKeys: {},
    blockers: [],
    ...over,
  }
}

/** The Project's Sessions read at `revision`, as `project_inputs` returns it: nothing pending before the first Apply. */
function inputsAt(revision: number): ProjectInputs_Serialize {
  return {
    desired: { projectId: PROJECT, revision, lifecycle: "open", settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") }, groups: [], sessions: [], captures: [] },
    keywords: { group: "GROUP", panel: "PANEL" },
    folders: [],
    pending: [],
    suggestions: [],
    panels: [],
    panelOffers: [],
  }
}

function report(over: Partial<ApplyReport_Serialize> = {}): ApplyReport_Serialize {
  return { projectId: PROJECT, operationId: "op", generation: 1, outcome: "applied", failures: [], foreign: [], leftovers: [], keptMissing: [], correctedValues: 0, patchedCopies: 0, footprint: { frames: 0, bytes: 0, cloned: 0 }, stop: null, ...over }
}

const OP = "44444444-4444-4444-4444-444444444444"
const running: ApplyStatus_Serialize = { state: "running", progress: { operationId: OP, projectId: PROJECT, phase: "reserved", startedAt: "2026-10-31T09:00:00Z", waiting: null }, cancelRequested: false }

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

describe("Apply sheet", () => {
  it("applies the reviewed basis, and a later read that differs blocks Apply until the user takes it", async () => {
    let reads = 0
    const applied: unknown[] = []
    mockIPC((command, args) => {
      if (command === "project_apply_preview") return preview(reads++ === 0 ? {} : { basisDigest: "digest-b", desiredRevision: 5 })
      if (command === "project_inputs") return inputsAt(4)
      if (command === "project_apply") {
        applied.push((args as { request: unknown }).request)
        return running
      }
      return null
    })
    const client = createQueryClient()
    render(
      <QueryClientProvider client={client}>
        <ApplySheet header={HEADER} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    // The reviewed read has arrived once Apply is enabled (the unavailable trigger is a different element).
    await waitFor(() => expect(screen.getByRole("button", { name: m.project_apply() })).not.toHaveAttribute("aria-disabled", "true"))
    // A background re-read moves the basis: the sheet keeps what was reviewed and refuses to apply it blind.
    await act(() => client.refetchQueries())
    expect(await screen.findByText(m.view_sheet_stale())).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.project_apply() })).toHaveAttribute("aria-disabled", "true")
    expect(applied).toEqual([])
  })

  it("Show latest: a read in flight before it never enables Apply, only the new read does", async () => {
    let inputsCalls = 0
    let previews = 0
    const held: Array<(rows: ProjectInputs_Serialize) => void> = []
    const hold = () => new Promise<ProjectInputs_Serialize>((resolve) => held.push(resolve))
    mockIPC((command) => {
      // Same Project revision throughout: only the basis digest moves.
      if (command === "project_apply_preview") return preview(previews++ === 0 ? {} : { basisDigest: "digest-b" })
      if (command === "project_inputs") return inputsCalls++ === 0 ? inputsAt(4) : hold()
      return null
    })
    const client = createQueryClient()
    render(
      <QueryClientProvider client={client}>
        <ApplySheet header={HEADER} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    const apply = () => screen.getByRole("button", { name: m.project_apply() })
    await waitFor(() => expect(apply()).not.toHaveAttribute("aria-disabled", "true"))
    // A background read starts and is held; the preview moves, so the sheet offers Show latest.
    void client.refetchQueries({ queryKey: applyPreviewQuery(PROJECT).queryKey })
    void client.fetchQuery({ ...inputsQuery(PROJECT), staleTime: 0 })
    await waitFor(() => expect(held.length).toBe(1))
    fireEvent.click(await screen.findByRole("button", { name: m.view_sheet_refresh() }))
    await waitFor(() => expect(held.length).toBe(2))
    expect(apply()).toHaveAttribute("aria-disabled", "true")
    // The old background reply arrives first.
    await act(async () => held[0]?.(inputsAt(4)))
    expect(apply()).toHaveAttribute("aria-disabled", "true")
    // The read Show latest started arrives: now Apply may enable.
    await act(async () => held[1]?.(inputsAt(4)))
    await waitFor(() => expect(apply()).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("lists every blocker with where it is resolved, and Apply stays unavailable", async () => {
    mockIPC((command) => {
      if (command === "project_apply_preview")
        return preview({ blockers: [{ blocker: "no_processing_location" }, { blocker: "original_offline", path: path("/Volumes/T7/a.fits"), locationId: "loc" }, { blocker: "leftovers_pending", count: 2 }] })
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ApplySheet header={HEADER} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    expect(await screen.findByText(m.apply_refused_no_folder(), { selector: "th, td, th *, td *" })).toBeInTheDocument()
    expect(screen.getByText(m.apply_blocker_original_offline({ path: "/Volumes/T7/a.fits" }))).toBeInTheDocument()
    expect(screen.getByText(m.view_review_previous_first())).toBeInTheDocument()
  })
})

describe("Apply run", () => {
  it("follows a started build by its id to its cancelled report, never reading it as applied", async () => {
    mockIPC((command) => {
      if (command === "project_apply") return running
      if (command === "project_apply_status") return { state: "settled", report: report({ operationId: OP, outcome: "canceled", stop: { code: "canceled" } }) }
      return null
    })
    const client = createQueryClient()
    const { useApplyRun } = await import("./apply-run")
    let seen: ReturnType<typeof useApplyRun> = null
    function Probe() {
      seen = useApplyRun(PROJECT)
      return null
    }
    render(<Probe />)
    act(() => startApply(client, { projectId: PROJECT, desiredRevision: 4, basisDigest: "digest-a", ticked: [] }))
    await waitFor(() => expect(seen?.phase).toBe("running"))
    expect(seen).toEqual({ phase: "running", progress: running.progress, cancelRequested: false, readFailure: null })
    await waitFor(() => expect(seen?.phase).toBe("settled"), { timeout: 3_000 })
    const settled = seen as unknown as { phase: "settled"; result: { ok: true; data: ApplyReport_Serialize } }
    expect(settled.result.ok).toBe(true)
    expect(settled.result.data.outcome).toBe("canceled")
    expect(stopText(m, settled.result.data.stop!)).toBe(m.apply_stop_canceled())
  })

  it("keeps a stale basis refusal as a refusal", async () => {
    mockIPC((command) => {
      if (command === "project_apply") throw { code: "conflict", retry: "review", successors: [], currentRevision: 5 }
      return null
    })
    const client = createQueryClient()
    const { useApplyRun } = await import("./apply-run")
    let seen: ReturnType<typeof useApplyRun> = null
    function Probe() {
      seen = useApplyRun(PROJECT)
      return null
    }
    render(<Probe />)
    act(() => startApply(client, { projectId: PROJECT, desiredRevision: 4, basisDigest: "stale", ticked: [] }))
    await waitFor(() => expect(seen?.phase).toBe("settled"))
    const settled = seen as unknown as { result: { ok: boolean; failure?: { source: string; error: { code: string } } } }
    expect(settled.result.ok).toBe(false)
    expect(settled.result.failure?.error.code).toBe("conflict")
  })
})

describe("words", () => {
  it("links a blocker that names a session to that session, in both locales", () => {
    const blocker = applyBlocker(m, { blocker: "calibration_unsettled", sessionId: "s1", kinds: ["dark"] }, () => "18 Sep · Ha", { to: "/projects/$projectId" })
    expect(blocker.link).toEqual({ to: "/sessions/$sessionId", params: { sessionId: "s1" } })
    expect(blocker.label).toBe(m.view_blocker_unsettled({ name: "18 Sep · Ha" }))
  })


  it("encodes an Output name like the source path", () => {
    expect(outputName("é.fits", path("/x")).payload).toEqual([...new TextEncoder().encode("é.fits")])
    expect(outputName("é", { encoding: "windows-utf16", payload: [], display: "C:\\x" }).payload).toEqual([0xe9])
  })
})

describe("Wrap up menu items", () => {
  const status = (over: Partial<WrapUpStatus>): WrapUpStatus => ({ projectId: PROJECT, lifecycle: "open", desiredRevision: 4, blocker: null, records: [], current: "clean_up", ...over })

  it("opens only the library's current action; a recorded one names its outcome, a later one what comes first", () => {
    const s = status({ records: [{ step: "clean_up", outcome: "skipped", operationId: null, recordedAt: "2026-10-29T10:00:00Z" }], current: "trash" })
    expect(wrapUpItemUnavailable(m, s, "clean_up", null)?.reason).toBe(m.stepflow_skip())
    expect(wrapUpItemUnavailable(m, s, "trash", null)).toBeUndefined()
    expect(wrapUpItemUnavailable(m, s, "archive", null)?.reason).toBe(m.wrapup_after({ step: m.common_move_to_trash() }))
  })

  it("holds the current action while changes are pending", () => {
    const gate = { reason: m.flow_wrapup_pending({ count: 2 }), blockers: [] }
    expect(wrapUpItemUnavailable(m, status({ blocker: { blocker: "pending_changes", count: 2 } }), "clean_up", gate)).toMatchObject(gate)
  })
})
