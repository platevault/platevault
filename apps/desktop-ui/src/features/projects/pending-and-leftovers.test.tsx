/**
 * astro_plan-bmt16 (T3-C): sourced pending changes on Sessions (VSEL-FR-12,
 * VSEL-FR-16; J25 S4), truthful read states on the View step, and the Apply
 * sheet's leftovers review (VSEL-FR-14, VSEL-FR-21; J25 S5, S7c-S7e), over a
 * mocked library host.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, PendingChange_Serialize, PreviousItem_Serialize, ProjectInputs_Serialize, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { resetApplyRuns } from "./apply-run"
import { staleDiff } from "./apply-words"
import { applyPreviewQuery, inputsQuery, previousItemsQuery } from "./queries"
import { kindText } from "./words"
import { sessionLabel } from "@/components/domain/session-label"

// The real comparison, observed: when it runs (never during render) and how often (once per pair of reads).
vi.mock("./apply-words", async (original) => {
  const words = await original<typeof import("./apply-words")>()
  return { ...words, staleDiff: vi.fn(words.staleDiff) }
})

const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const S3 = "66666666-6666-6666-6666-666666666666"
const G1 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000
const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const GROUP = "Rig · Framing 1"

function inputs(pending: PendingChange_Serialize[] = [], captures: ProjectInputs_Serialize["desired"]["captures"] = []): ProjectInputs_Serialize {
  const member = { sessionId: S1, groupId: G1, placement: "framing" as const, targetId: "t", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } }
  return {
    desired: {
      projectId: P,
      revision: 4,
      lifecycle: "open",
      settings: { mode: "copies", keywords: null, profileId: null, parent: path("/p") },
      groups: [{ id: G1, rigId: "rig", name: GROUP, panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: [member.targetId] }],
      sessions: [member, { ...member, sessionId: S3 }],
      captures,
    },
    keywords: { group: "GROUP", panel: "PANEL" },
    folders: [],
    pending,
    suggestions: [],
    panels: [],
    panelOffers: [],
    heldFrames: [],
  }
}

const capture = (sessionId: string, n: number, state: "included" | "excluded") => ({
  captureKey: `${sessionId}-${n}`,
  sessionId,
  copies: [],
  inclusion: state === "included" ? ({ state, basis: "usable" } as const) : ({ state, basis: "unusable" } as const),
  qualityWhenAdded: "usable" as const,
})
const lightEntry = (captureKey: string): ApplyPreview_Serialize["entries"][number] => ({ path: path(`/p/Cygnus HOO/View/${captureKey}.fits`), source: { source: "light", captureKey, assetId: `asset-${captureKey}` }, placement: { kind: "copy" }, sizeBytes: 1 })

const basePreview: ApplyPreview_Serialize = { projectId: P, desiredRevision: 4, appliedGeneration: 1, basisDigest: "d", projectFolder: path("/p/Cygnus HOO"), mode: "copies", entries: [], footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, freeBytes: null, freeUnreadable: false, foreign: [], changedCopies: [], leftovers: [], darkKeys: {}, blockers: [] }

const evidence = { path: path("/p/Cygnus HOO/View (previous)/x"), root: null, kind: { kind: "file" as const }, fingerprint: { identity: { volume: { filesystem: "apfs", stableId: null, fileIdsStable: true, case: "sensitive" as const, normalization: "sensitive" as const }, fileId: null }, sizeBytes: 1, modifiedNs: "0", contentSha256: null }, sha256: "ab" }
const leftover = (name: string, reason: PreviousItem_Serialize["reason"], review: PreviousItem_Serialize["review"]): PreviousItem_Serialize => ({ path: path(`View (previous)/${name}`), reason, evidence, review })

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: fields })
    const answer = answers[command]
    if (answer) return answer(fields)
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "library_list_locations":
      case "library_list_operations":
      case "project_previous_items":
      case "prepare_profiles":
        return []
      case "project_list":
        return [summary]
      case "project_inputs":
        return inputs()
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_apply_preview":
        return basePreview
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderAt(search: string) {
  const history = createMemoryHistory({ initialEntries: [`/projects/${P}?${search}`] })
  const client = createQueryClient()
  render(<AppRoot router={createAppRouter(history)} client={client} />)
  return client
}

const failure = () => {
  throw { code: "persistence_failure", retry: "retry", successors: [] }
}
const sectionOf = async (title: string) => (await screen.findByRole("heading", { name: new RegExp(title.replace(/[()]/g, "\\$&")) })).closest("section")!
const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }

beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Element.prototype.scrollIntoView = () => {}
})
afterAll(() => {
  globalThis.ResizeObserver = original.resizeObserver
  Element.prototype.scrollIntoView = original.scrollIntoView
})
afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
  act(() => setLocale("en-GB"))
})

describe("Sessions step: sourced pending changes (VSEL-FR-12; J25 S4)", { timeout: TEST_MS }, () => {
  const pending: PendingChange_Serialize[] = [
    { change: "session_added", sessionId: S1, groupId: G1 },
    { change: "calibration_changed", sessionId: S3, kind: "flat", from: { state: "declined" }, to: { state: "declined" } },
  ]
  const rowMenu = async (user: ReturnType<typeof userEvent.setup>, name: string) => user.click(await screen.findByRole("button", { name: m.actions_for({ name }) }))

  it("lists each pending change with its source and the frames an added session brings", async () => {
    const captures = [...Array.from({ length: 10 }, (_, n) => capture(S1, n, "included")), capture(S1, 99, "excluded"), capture(S1, 98, "excluded")]
    host({ project_inputs: () => inputs(pending, captures) })
    renderAt("stage=sessions")
    const section = await sectionOf(m.project_pending_changes())
    const added = m.pending_session_added_frames({ session: "–", group: GROUP, frames: m.project_frames_count({ count: 10, n: 10 }) })
    const added_row = await within(section).findByRole("row", { name: new RegExp(added) })
    expect(added_row.textContent).toContain(m.project_change_source_project())
    const calibration = within(section).getByRole("row", { name: new RegExp(m.project_change_calibration({ kind: kindText(m, "flat"), session: "–" })) })
    expect(calibration.textContent).toContain(m.project_change_source_calibration())
  })

  it("offers Discard on the Project's own change and none on a calibration reassignment, which offers Remove session from Project", async () => {
    const user = userEvent.setup()
    host({ project_inputs: () => inputs(pending, [capture(S1, 0, "included")]) })
    renderAt("stage=sessions")
    await rowMenu(user, m.pending_session_added_frames({ session: "–", group: GROUP, frames: m.project_frames_count({ count: 1, n: 1 }) }))
    expect(await screen.findByRole("menuitem", { name: m.project_discard() })).toBeInTheDocument()
    await user.keyboard("{Escape}")
    await rowMenu(user, m.project_change_calibration({ kind: kindText(m, "flat"), session: "–" }))
    expect(await screen.findByRole("menuitem", { name: m.project_open_session() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.project_discard() })).not.toBeInTheDocument()
    expect(screen.getByRole("menuitem", { name: new RegExp(m.project_remove_session()) })).toBeInTheDocument()
  })

  it("reads a failed list as unread with Retry, never as no pending changes", async () => {
    const user = userEvent.setup()
    let fail = true
    host({ project_inputs: () => (fail ? failure() : inputs(pending)) })
    renderAt("stage=sessions")
    // The Sessions step itself shows its own failure; the pending list is not shown as empty beside it.
    await screen.findByRole("button", { name: m.verb_retry() })
    expect(screen.queryByText(m.project_no_pending_changes())).not.toBeInTheDocument()
    fail = false
    await user.click(screen.getByRole("button", { name: m.verb_retry() }))
    const section = await sectionOf(m.project_pending_changes())
    expect(await within(section).findByText(m.project_change_source_calibration())).toBeInTheDocument()
  })
})

describe("View step: read states (VSEL-FR-12, VSEL-FR-16; J25 S4)", { timeout: TEST_MS }, () => {
  it("shows a failed pending read with Retry in place of No pending changes, then the list once it reads", async () => {
    const user = userEvent.setup()
    let fail = true
    host({ project_inputs: () => (fail ? failure() : inputs([{ change: "session_added", sessionId: S1, groupId: G1 }])) })
    renderAt("stage=view")
    const section = await sectionOf(m.project_pending_changes())
    const retry = await within(section).findByRole("button", { name: m.verb_retry() })
    expect(within(section).queryByText(m.project_no_pending_changes())).not.toBeInTheDocument()
    fail = false
    await user.click(retry)
    expect(await within(section).findByText(m.pending_session_added({ session: "–", group: GROUP }))).toBeInTheDocument()
    expect(within(section).queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
  })

  it("shows a pending read in flight as loading, not as No pending changes", async () => {
    host({ project_inputs: () => new Promise(() => undefined) })
    renderAt("stage=view")
    const section = await sectionOf(m.project_pending_changes())
    expect(within(section).getByRole("status")).toHaveTextContent(m.common_loading())
    expect(within(section).queryByText(m.project_no_pending_changes())).not.toBeInTheDocument()
  })

  it("shows a failed View (previous) read with Retry in place of the empty folder", async () => {
    const user = userEvent.setup()
    let fail = true
    host({ project_previous_items: () => (fail ? failure() : [leftover("a.fits", "changed_copy", "pending")]) })
    renderAt("stage=view")
    const section = await sectionOf(m.project_previous_title())
    const retry = await within(section).findByRole("button", { name: m.verb_retry() })
    expect(within(section).queryByText(m.view_previous_empty())).not.toBeInTheDocument()
    fail = false
    await user.click(retry)
    expect(await within(section).findByRole("row", { name: /a\.fits/ })).toBeInTheDocument()
  })

  it("shows a failed refetch of an empty pending list as failed with Retry, not as No pending changes, then recovers", async () => {
    const user = userEvent.setup()
    let fail = false
    const added: PendingChange_Serialize = { change: "session_added", sessionId: S1, groupId: G1 }
    let rows: PendingChange_Serialize[] = []
    const client = (() => {
      host({ project_inputs: () => (fail ? failure() : inputs(rows)) })
      return renderAt("stage=view")
    })()
    expect(await screen.findByText(m.project_no_pending_changes())).toBeInTheDocument()
    fail = true
    await act(() => client.refetchQueries({ queryKey: inputsQuery(P).queryKey }))
    const section = await sectionOf(m.project_pending_changes())
    const retry = await within(section).findByRole("button", { name: m.verb_retry() })
    expect(within(section).queryByText(m.project_no_pending_changes())).not.toBeInTheDocument()
    expect(within(section).queryByRole("table")).not.toBeInTheDocument()
    fail = false
    rows = [added]
    await user.click(retry)
    expect(await within(section).findByText(m.pending_session_added({ session: "–", group: GROUP }))).toBeInTheDocument()
    expect(within(section).queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
  })

  it("hides the last pending rows while a refetch has failed", async () => {
    let fail = false
    const client = (() => {
      host({ project_inputs: () => (fail ? failure() : inputs([{ change: "session_added", sessionId: S1, groupId: G1 }])) })
      return renderAt("stage=view")
    })()
    const section = await sectionOf(m.project_pending_changes())
    expect(await within(section).findByText(m.pending_session_added({ session: "–", group: GROUP }))).toBeInTheDocument()
    fail = true
    await act(() => client.refetchQueries({ queryKey: inputsQuery(P).queryKey }))
    await within(section).findByRole("button", { name: m.verb_retry() })
    expect(within(section).queryByText(m.pending_session_added({ session: "–", group: GROUP }))).not.toBeInTheDocument()
    expect(within(section).queryByRole("table")).not.toBeInTheDocument()
  })

  it("shows a failed refetch of an empty View (previous) list as failed with Retry, not as the empty folder, then recovers", async () => {
    const user = userEvent.setup()
    let fail = false
    let items: PreviousItem_Serialize[] = []
    const client = (() => {
      host({ project_previous_items: () => (fail ? failure() : items) })
      return renderAt("stage=view")
    })()
    expect(await screen.findByText(m.view_previous_empty())).toBeInTheDocument()
    fail = true
    await act(() => client.refetchQueries({ queryKey: previousItemsQuery(P).queryKey }))
    const section = await sectionOf(m.project_previous_title())
    const retry = await within(section).findByRole("button", { name: m.verb_retry() })
    expect(within(section).queryByText(m.view_previous_empty())).not.toBeInTheDocument()
    expect(within(section).queryByRole("table")).not.toBeInTheDocument()
    fail = false
    items = [leftover("a.fits", "changed_copy", "pending")]
    await user.click(retry)
    expect(await within(section).findByRole("row", { name: /a\.fits/ })).toBeInTheDocument()
  })

  it("hides the last View (previous) rows while a refetch has failed", async () => {
    let fail = false
    const client = (() => {
      host({ project_previous_items: () => (fail ? failure() : [leftover("a.fits", "changed_copy", "pending")]) })
      return renderAt("stage=view")
    })()
    const section = await sectionOf(m.project_previous_title())
    expect(await within(section).findByRole("row", { name: /a\.fits/ })).toBeInTheDocument()
    fail = true
    await act(() => client.refetchQueries({ queryKey: previousItemsQuery(P).queryKey }))
    await within(section).findByRole("button", { name: m.verb_retry() })
    expect(within(section).queryByRole("row", { name: /a\.fits/ })).not.toBeInTheDocument()
  })

  it("states zero as a fact once both reads succeed", async () => {
    host()
    renderAt("stage=view")
    expect(await screen.findByText(m.project_no_pending_changes())).toBeInTheDocument()
    expect(await screen.findByText(m.view_previous_empty())).toBeInTheDocument()
  })
})

describe("Apply sheet: leftovers and kept files (VSEL-FR-14, VSEL-FR-21; J25 S7c-S7e)", { timeout: TEST_MS }, () => {
  const apply = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: m.project_apply() })
  const menu = async (user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement, name: string) => user.click(await within(dialog).findByRole("button", { name: m.actions_for({ name }) }))

  it("lists the unreviewed leftovers first, skips the kept note, and enables Apply once each is decided", async () => {
    const user = userEvent.setup()
    const decided: Record<string, string> = {}
    const items = () =>
      [leftover("changed.fits", "changed_copy", "pending"), leftover("note.txt", "unticked_file", "pending"), leftover("kept.txt", "unticked_file", "kept")]
        .filter((i) => decided[i.path.display] !== "trashed" && decided[i.path.display] !== "moved")
        .map((i) => (decided[i.path.display] === "kept" ? { ...i, review: "kept" as const } : i))
    const { sent } = host({
      project_apply_preview: () => {
        const leftovers = items()
        const pendingCount = leftovers.filter((l) => l.review === "pending").length
        return { ...basePreview, leftovers, blockers: pendingCount > 0 ? [{ blocker: "leftovers_pending", count: pendingCount }] : [] }
      },
      project_review_previous_item: (args) => {
        decided[(args.path as NativePathWire).display] = args.resolution as string
        return null
      },
    })
    renderAt("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    const table = await within(dialog).findByRole("table", { name: m.project_previous_title() })
    // Listed before anything else in the sheet; the kept note is not asked about again.
    expect(dialog.querySelector("section")).toContainElement(table)
    expect(within(table).getAllByRole("row").slice(1).map((r) => r.textContent)).toEqual([expect.stringContaining("changed.fits"), expect.stringContaining("note.txt")])
    expect(within(dialog).queryByText(/kept\.txt/)).not.toBeInTheDocument()
    expect(apply(dialog)).toHaveAttribute("aria-disabled", "true")

    await menu(user, dialog, "View (previous)/note.txt")
    await user.click(await screen.findByRole("menuitem", { name: m.status_keep() }))
    await waitFor(() => expect(sent("project_review_previous_item")).toHaveLength(1))
    // One is still unreviewed: Apply stays disabled.
    await waitFor(() => expect(within(within(dialog).getByRole("table", { name: m.project_previous_title() })).getAllByRole("row")).toHaveLength(2))
    expect(apply(dialog)).toHaveAttribute("aria-disabled", "true")

    await menu(user, dialog, "View (previous)/changed.fits")
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(m.common_move_to_trash()) }))
    const confirm = await screen.findByRole("alertdialog")
    await user.click(within(confirm).getByRole("button", { name: m.common_move_to_trash() }))
    await waitFor(() => expect(sent("project_review_previous_item").map((c) => c.args.resolution)).toEqual(["kept", "trashed"]))
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).queryByRole("table", { name: m.project_previous_title() })).not.toBeInTheDocument()
  })

  it("offers the next sheet no choice for a note already kept", async () => {
    host({ project_apply_preview: () => ({ ...basePreview, leftovers: [leftover("note.txt", "unticked_file", "kept")] }) })
    renderAt("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).queryByRole("table", { name: m.project_previous_title() })).not.toBeInTheDocument()
    expect(within(dialog).queryByText(/note\.txt/)).not.toBeInTheDocument()
  })

  it("names a kept file that is gone from disk before Apply, without blocking Apply", async () => {
    host({ project_apply_preview: () => ({ ...basePreview, keptMissing: [path("View (previous)/note.txt")] }) })
    renderAt("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    const table = await within(dialog).findByRole("table", { name: m.apply_sheet_kept_missing() })
    expect(within(table).getByText("View (previous)/note.txt")).toBeInTheDocument()
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("lists the exact lights an added session brings, not its excluded ones", async () => {
    const captures = [...Array.from({ length: 10 }, (_, n) => capture(S1, n, "included")), capture(S1, 50, "excluded"), capture(S1, 51, "excluded")]
    host({
      project_apply_preview: () => ({ ...basePreview, entries: captures.slice(0, 10).map((c) => lightEntry(c.captureKey)) }),
      project_inputs: () => inputs([{ change: "session_added", sessionId: S1, groupId: G1 }], captures),
    })
    renderAt("stage=view&apply=open")
    const dialog = await screen.findByRole("dialog")
    expect(await within(dialog).findByText(m.pending_session_added_frames({ session: "–", group: GROUP, frames: m.project_frames_count({ count: 10, n: 10 }) }))).toBeInTheDocument()
  })

  it("names a kept file that goes missing while the sheet is open, without blocking Apply, and drops it once it is back", async () => {
    let missing: NativePathWire[] = []
    const client = (() => {
      host({ project_apply_preview: () => ({ ...basePreview, keptMissing: missing }) })
      return renderAt("stage=view&apply=open")
    })()
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).queryByRole("table", { name: m.apply_sheet_kept_missing() })).not.toBeInTheDocument()
    missing = [path("View (previous)/note.txt")]
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    const table = await within(dialog).findByRole("table", { name: m.apply_sheet_kept_missing() })
    expect(within(table).getByText("View (previous)/note.txt")).toBeInTheDocument()
    expect(within(dialog).queryByText(m.view_sheet_stale())).not.toBeInTheDocument()
    expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true")
    missing = []
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    await waitFor(() => expect(within(dialog).queryByRole("table", { name: m.apply_sheet_kept_missing() })).not.toBeInTheDocument())
  })

  it("names what changed when the plan moves under an open sheet", async () => {
    let reads = 0
    const client = (() => {
      host({ project_apply_preview: () => (reads++ === 0 ? basePreview : { ...basePreview, desiredRevision: 5, basisDigest: "d2", entries: [lightEntry("x-0")] }) })
      return renderAt("stage=view&apply=open")
    })()
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    const notice = await within(dialog).findByText(m.view_sheet_stale())
    expect(notice).toBeInTheDocument()
    expect(within(dialog).getByText(m.view_stale_revision({ from: "4", to: "5" }))).toBeInTheDocument()
    expect(within(dialog).getByText(m.view_stale_count({ label: m.view_entries(), from: "0", to: "1" }))).toBeInTheDocument()
    expect(apply(dialog)).toHaveAttribute("aria-disabled", "true")
  })

  it("names the blocker a one-for-one replacement swapped, and compares once per pair of reads", async () => {
    const changed = (name: string) => ({ blocker: "original_changed" as const, path: path(name), change: "changed" as const })
    let reads = 0
    const client = (() => {
      host({ project_apply_preview: () => (reads++ === 0 ? { ...basePreview, blockers: [changed("old-light.fits")] } : { ...basePreview, desiredRevision: 5, basisDigest: "d2", blockers: [changed("new-light.fits")] }) })
      return renderAt("stage=view&apply=open")
    })()
    const dialog = await screen.findByRole("dialog")
    await within(dialog).findByText(m.apply_blocker_original_changed({ path: "old-light.fits" }))
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    await within(dialog).findByText(m.view_sheet_stale())
    expect(within(dialog).getByText(m.view_stale_count({ label: m.view_stale_blockers(), from: m.apply_blocker_original_changed({ path: "old-light.fits" }), to: m.apply_blocker_original_changed({ path: "new-light.fits" }) }))).toBeInTheDocument()
    // The same data read again re-renders the sheet but runs no comparison.
    const calls = vi.mocked(staleDiff).mock.calls.length
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    expect(vi.mocked(staleDiff).mock.calls.length).toBe(calls)
  })

  const sessionRead = (args: Record<string, unknown>) => {
    const night = args.sessionId === S1 ? "2026-09-18" : "2026-09-19"
    const summary = { session: { id: args.sessionId, key: `capture-v1|type=light|night=${night}|filter=Ha|exposure_s=300`, framing: null, dateBasis: null }, locationIds: [], availability: "online", lastObservedAt: "2026-10-01T00:00:00Z", assetCount: 0, captureCount: 0, provisional: false, successors: [] }
    return { detail: { summary, assets: [], members: [], associations: [], lineage: [] }, targetAssessments: [] }
  }
  const pinDrift = (sessionId: string) => ({ blocker: "pin_drift" as const, sessionId, kind: "flat" as const, path: null, health: "missing" as const })

  it("names the session of each side when a drifted pin moves from one session to another", async () => {
    let reads = 0
    const client = (() => {
      host({
        library_session: sessionRead,
        project_apply_preview: () => (reads++ === 0 ? { ...basePreview, blockers: [pinDrift(S1)] } : { ...basePreview, desiredRevision: 5, basisDigest: "d2", blockers: [pinDrift(S3)] }),
      })
      return renderAt("stage=view&apply=open")
    })()
    const dialog = await screen.findByRole("dialog")
    await within(dialog).findAllByText(m.project_pin_missing({ kind: kindText(m, "flat") }))
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    const pinLine = (sessionId: string) => m.view_stale_blocker({ label: m.project_pin_missing({ kind: kindText(m, "flat") }), where: sessionLabel(m, sessionRead({ sessionId }).detail.summary.session as Parameters<typeof sessionLabel>[1]) })
    expect(pinLine(S1)).not.toBe(pinLine(S3))
    expect(await within(dialog).findByText(m.view_stale_count({ label: m.view_stale_blockers(), from: pinLine(S1), to: pinLine(S3) }))).toBeInTheDocument()
  })

  it("commits a stale sheet with Apply disabled before the 10k comparison runs, and runs it once per change", async () => {
    const many = Array.from({ length: 10_000 }, (_, n) => lightEntry(`l-${n}`))
    let latest: ApplyPreview_Serialize = { ...basePreview, entries: many }
    const client = (() => {
      host({ project_apply_preview: () => latest })
      return renderAt("stage=view&apply=open")
    })()
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"), { timeout: 20_000 })
    // At each call, what the user already sees: a diff run during render would find the sheet not yet stale.
    const seen: { stale: boolean; disabled: string | null }[] = []
    const real = vi.mocked(staleDiff).getMockImplementation()!
    vi.mocked(staleDiff).mockImplementation((a, b) => {
      seen.push({ stale: within(dialog).queryByText(m.view_sheet_stale()) !== null, disabled: apply(dialog).getAttribute("aria-disabled") })
      return real(a, b)
    })
    try {
      // Same entries, new revision: stale with no membership change.
      latest = { ...basePreview, desiredRevision: 5, basisDigest: "d2", entries: many.map((e) => ({ ...e })) }
      await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
      expect(await within(dialog).findByText(m.view_stale_revision({ from: "4", to: "5" }))).toBeInTheDocument()
      expect(seen).toEqual([{ stale: true, disabled: "true" }])
      // Unchanged data read twice more: no comparison.
      await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
      await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
      expect(seen).toHaveLength(1)
      // Changed data: one comparison, again after the commit.
      latest = { ...latest, desiredRevision: 6, basisDigest: "d3", entries: many.map((e, n) => (n === 0 ? lightEntry("new-0") : e)) }
      await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
      expect(await within(dialog).findByText(m.view_stale_revision({ from: "4", to: "6" }))).toBeInTheDocument()
      expect(within(dialog).getByText(m.view_stale_count({ label: m.view_entries(), from: "/p/Cygnus HOO/View/l-0.fits", to: "/p/Cygnus HOO/View/new-0.fits" }))).toBeInTheDocument()
      expect(seen).toEqual([
        { stale: true, disabled: "true" },
        { stale: true, disabled: "true" },
      ])
    } finally {
      vi.mocked(staleDiff).mockImplementation(real)
    }
  })

  it("keeps the stale lines and runs no comparison when a refetch fails", async () => {
    let reads = 0
    let fail = false
    const client = (() => {
      host({ project_apply_preview: () => (fail ? failure() : reads++ === 0 ? basePreview : { ...basePreview, desiredRevision: 5, basisDigest: "d2", entries: [lightEntry("x-0")] }) })
      return renderAt("stage=view&apply=open")
    })()
    const dialog = await screen.findByRole("dialog")
    await waitFor(() => expect(apply(dialog)).not.toHaveAttribute("aria-disabled", "true"))
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    const line = m.view_stale_count({ label: m.view_entries(), from: "0", to: "1" })
    await within(dialog).findByText(line)
    const calls = vi.mocked(staleDiff).mock.calls.length
    fail = true
    await act(() => client.refetchQueries({ queryKey: applyPreviewQuery(P).queryKey }))
    await within(dialog).findByRole("button", { name: m.verb_retry() })
    expect(within(dialog).getByText(line)).toBeInTheDocument()
    expect(apply(dialog)).toHaveAttribute("aria-disabled", "true")
    expect(vi.mocked(staleDiff).mock.calls.length).toBe(calls)
  })
})
