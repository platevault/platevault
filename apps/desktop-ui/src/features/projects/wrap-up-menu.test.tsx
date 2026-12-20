/**
 * Wrap up… (D-W180): one item in the Project menu opens one guided dialog,
 * Clean up, Move to Trash and Finish, resuming at the step the library has
 * not recorded. Each step shows only its settings, with one Proceed and Back;
 * Finish preselects the Default destination for Archive and close; confirm
 * calls the library with the chosen settings; Escape and Cancel change nothing.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ArchiveReview, CleanUpReview, NativePathWire, ProjectInputs_Serialize, ProjectSummary, TrashReview, WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { formatBytes, formatCount } from "@/lib/format"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { resetCloseRuns } from "./close-run"
import { ProjectPage } from "./project-page"
import { ProjectsPage } from "./projects-page"
import { resetArchiveChoices } from "./wrap-up"
import { openWrapUp } from "./wrap-up.test-utils"

const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000

const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const INPUTS: ProjectInputs_Serialize = {
  desired: { projectId: P, revision: 4, lifecycle: "open", settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") }, groups: [], sessions: [], captures: [] },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
  heldFrames: [],
}
const recorded = (step: "clean_up" | "trash") => ({ step, outcome: "finished" as const, operationId: null, recordedAt: "2026-10-29T10:00:00Z" })
let status: WrapUpStatus = { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [recorded("clean_up"), recorded("trash")], current: "archive", transitions: [] }
const atStep = (current: "clean_up" | "trash" | "archive") => {
  const order = ["clean_up", "trash"] as const
  status = { ...status, current, records: order.slice(0, ["clean_up", "trash", "archive"].indexOf(current)).map(recorded) }
}
const dest = (id: string, name: string, isDefault: boolean, availability = "available") => ({ location: { id, name, lifecycle: "active", availability }, isDefault })
const file = (assetId: string, root: string) => ({ assetId, from: path(`/Astro-T7/Captures/${assetId}.fit`), to: path(`/${root}/${assetId}.fit`), sizeBytes: 5 })

function review(destination: string, over: Partial<ArchiveReview> = {}): ArchiveReview {
  return { projectId: P, destination, sessions: [{ sessionId: S1, files: [file("a1", destination)], keptBy: [], hold: null }], links: [], destinationCheck: { volume: { filesystem: "ext4", stableId: "uuid-t7", fileIdsStable: true, case: "sensitive", normalization: "sensitive" }, identityMatches: true, freeBytes: 2_000_000, writability: { state: "writable" } }, destinationRefusal: null, digest: "d", emptyReason: null, ...over }
}

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer>) {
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
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
      case "library_list_locations":
      case "library_list_operations":
      case "prepare_profiles":
      case "project_previous_items":
        return []
      case "project_list":
        return [summary]
      case "project_rows":
        return [{ ...summary, work: { pendingChanges: 0, next: null } }]
      case "project_inputs":
        return INPUTS
      case "project_progress":
        return { projectId: P, revision: 4, goals: [], warnings: [] }
      case "project_wrap_up_status":
        return status
      default:
        return null
    }
  })
  return { sent: (command: string) => calls.filter((c) => c.command === command) }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/projects", component: ProjectsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage }),
  ]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
  return { history }
}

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
  resetCloseRuns()
  resetArchiveChoices()
  status = { ...status, blocker: null }
})

const cleanUpReview: CleanUpReview = {
  projectId: P,
  desiredRevision: 4,
  generation: 1,
  digest: "c",
  locations: [],
  entries: [
    {
      path: path("/p/Cygnus HOO/View/a.fit"),
      kind: { kind: "placed", seq: 1, placement: { kind: "copy" } },
      sizeBytes: 10,
      preselected: true,
      otherProjects: [],
      retainedOriginal: { evidence: "on_record", root: path("/A"), path: path("/A/a.fit"), sizeBytes: 10, sha256: "ab".repeat(32) },
      evidence: { identity: null, sha256: null, linkTarget: null },
      action: { action: "trash" },
    },
  ],
}
const trashReview: TrashReview = {
  projectId: P,
  desiredRevision: 4,
  digest: "t",
  groups: [{ group: "rejected_frames", preselected: true, sizeBytes: 20, items: [{ id: "r", files: [path("/A/r1.fit"), path("/A/r2.fit")], sizeBytes: 20, kept: null }], refused: [] }],
  protectedMasters: [],
}

const menuButton = () => screen.getByRole("button", { name: m.project_noun() })
/** Opens Wrap up…; it resumes at the first step the library has not recorded. */
async function openItem(user: ReturnType<typeof userEvent.setup>) {
  return openWrapUp(user)
}

describe("Wrap up menu", { timeout: TEST_MS }, () => {
  it("is one Wrap up… item that opens the guided dialog at the current step, with Back", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const { sent } = host({ project_trash_review: () => trashReview })
    renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.project_noun() }))
    const menu = await screen.findByRole("menu")
    expect(within(menu).getAllByRole("menuitem").filter((i) => i.getAttribute("aria-label")?.startsWith(m.wrapup_action()))).toHaveLength(1)
    expect(within(menu).queryByRole("menuitem", { name: `${m.wrapup_clean_up()}…` })).toBeNull()
    expect(within(menu).queryByRole("menuitem", { name: `${m.wrapup_close_title()}…` })).toBeNull()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull())
    const dialog = await openItem(user)
    expect(await within(dialog).findByText(m.wrapup_files_to_trash({ count: "2" }))).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.projects_wrap_up_back() }))
    await waitFor(() => expect(sent("project_reopen_wrap_up_step")).toHaveLength(1))
    expect(sent("project_reopen_wrap_up_step")[0]!.args).toMatchObject({ projectId: P, step: "clean_up" })
  })

  it("keeps a menu opened while Sessions loads open, with the same item focused, once it loads", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    let release: (value: ProjectInputs_Serialize) => void = () => {}
    const held = new Promise<ProjectInputs_Serialize>((resolve) => (release = resolve))
    const { sent } = host({ project_inputs: () => held })
    renderAt(`/projects/${P}`)
    const trigger = await screen.findByRole("button", { name: m.project_noun() })
    await waitFor(() => expect(sent("project_inputs").length).toBeGreaterThan(0))
    trigger.focus()
    await user.keyboard("{Enter}")
    const menu = await screen.findByRole("menu")
    await user.keyboard("{ArrowDown}")
    const focused = document.activeElement
    expect(focused).toHaveAttribute("role", "menuitem")
    release(INPUTS)
    await waitFor(() => expect(screen.queryByLabelText(m.common_loading())).toBeNull())
    await screen.findByText(m.project_groups())
    expect(menu.isConnected).toBe(true)
    expect(screen.getByRole("menu")).toBe(menu)
    expect(document.activeElement).toBe(focused)
  })

  it("shows a failed status read with Retry, and Retry reads it again", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    let failing = true
    const { sent } = host({
      project_wrap_up_status: () => {
        if (failing) throw { code: "persistence_failure", message: "status unreadable" }
        return status
      },
    })
    renderAt(`/projects/${P}`)
    const alert = await screen.findByRole("alert")
    const retry = within(alert).getByRole("button", { name: m.verb_retry() })
    const reads = sent("project_wrap_up_status").length
    failing = false
    await user.click(retry)
    await waitFor(() => expect(sent("project_wrap_up_status").length).toBe(reads + 1))
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull())
    await user.click(menuButton())
    const menu = await screen.findByRole("menu")
    expect(within(menu).getByRole("menuitem", { name: `${m.wrapup_action()}…` })).not.toHaveAttribute("aria-disabled", "true")
  })

  it("opens at Clean up with only which intermediates go, and confirms them", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    const { sent } = host({ project_clean_up_review: () => cleanUpReview, project_clean_up: () => ({ results: [] }) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect(await within(dialog).findByText("/p/Cygnus HOO/View/a.fit")).toBeInTheDocument()
    expect(within(dialog).queryByRole("combobox")).toBeNull()
    expect(within(dialog).getByText(m.wrapup_entries_to_clean({ count: "1" }))).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ projectId: P, desiredRevision: 4, generation: 1, digest: "c", selected: [cleanUpReview.entries[0]!.path] })
  })

  it("opens at Move to Trash with only what goes, and moves the ticked groups", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const { sent } = host({ project_trash_review: () => trashReview, project_wrap_up_trash: () => ({ moved: [], refused: [] }) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect(await within(dialog).findByText(m.wrapup_files_to_trash({ count: "2" }))).toBeInTheDocument()
    expect(within(dialog).queryByRole("combobox")).toBeNull()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_wrap_up_trash")).toHaveLength(1))
    expect(sent("project_wrap_up_trash")[0]!.args.request).toEqual({ projectId: P, digest: "t", ticked: ["rejected_frames"] })
  })

  it("skips Move to Trash with nothing ticked and reports no move (PRJ-AC-31)", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const unticked: TrashReview = { ...trashReview, groups: trashReview.groups.map((g) => ({ ...g, preselected: false })) }
    let releaseWrite: () => void = () => {}
    const heldWrite = new Promise<void>((resolve) => (releaseWrite = resolve))
    const { sent } = host({ project_trash_review: () => unticked, project_wrap_up_trash: () => heldWrite.then(() => ({ moved: [], refused: [] })) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect(await within(dialog).findByText(m.wrapup_files_to_trash({ count: "0" }))).toBeInTheDocument()
    const proceed = within(dialog).getByRole("button", { name: m.stepflow_proceed() })
    await user.click(proceed)
    await waitFor(() => expect(sent("project_wrap_up_trash")).toHaveLength(1))
    expect(sent("project_wrap_up_trash")[0]!.args.request).toEqual({ projectId: P, digest: "t", ticked: [] })
    await waitFor(() => expect(proceed).toHaveAttribute("aria-busy", "true"))
    releaseWrite()
    await waitFor(() => expect(proceed).not.toHaveAttribute("aria-busy"))
    expect(screen.queryByText(m.wrapup_trash_done({ moved: 0, refused: 0 }))).toBeNull()
  })

  it("opens Finish with the Default destination preselected and the originals' fate, and archives there", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", false), dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect(await within(dialog).findByRole("combobox", { name: m.wrapup_destination() })).toHaveTextContent(m.wrapup_destination_default({ name: "Archive/Long-term" }))
    expect(within(dialog).getByRole("combobox", { name: m.wrapup_originals() })).toHaveTextContent(m.common_move_to_trash())
    expect(within(dialog).getByRole("combobox", { name: m.wrapup_originals() })).not.toBeDisabled()
    expect(within(dialog).getAllByRole("combobox")).toHaveLength(2)
    expect(await within(dialog).findByText(m.wrapup_files_to_archive({ count: "1" }))).toBeInTheDocument()
    const confirm = within(dialog).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm)
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect(sent("project_close")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, archive: { destination: "loc-b", sessions: [S1], digest: "d", originals: "trash" } })
  })

  it("archives keeping the originals when Keep originals is picked (STO-FR-06, D-W174)", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const { sent } = host({
      archive_destinations: () => [dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    await within(dialog).findByText(m.wrapup_files_to_archive({ count: "1" }))
    await user.click(within(dialog).getByRole("combobox", { name: m.wrapup_originals() }))
    const options = (await screen.findAllByRole("option")).map((o) => o.textContent)
    expect(options).toEqual([m.common_move_to_trash(), m.wrapup_keep_originals()])
    await user.click(screen.getByRole("option", { name: m.wrapup_keep_originals() }))
    expect(within(dialog).getByRole("combobox", { name: m.wrapup_originals() })).toHaveTextContent(m.wrapup_keep_originals())
    const confirm = within(dialog).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm)
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect(sent("project_close")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, archive: { destination: "loc-b", sessions: [S1], digest: "d", originals: "keep" } })
  })

  it("changes nothing on Escape or Cancel", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const { sent } = host({
      archive_destinations: () => [dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    renderAt(`/projects/${P}`)
    let dialog = await openItem(user)
    await within(dialog).findByText(m.wrapup_files_to_archive({ count: "1" }))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    dialog = await openItem(user)
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await waitFor(() => expect(menuButton()).toHaveFocus())
    expect(sent("project_close")).toHaveLength(0)
    expect(sent("archive_default_set")).toHaveLength(0)
  })

  it("keeps the offline Default visible, names its refusal and holds Archive", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const { sent } = host({ archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true, "offline")], project_wrap_up_archive_review: () => review("loc-a") })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_online() })
    expect(await within(dialog).findByText(refusal)).toBeInTheDocument()
    const confirm = within(dialog).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await waitFor(() => expect(confirm).toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm)
    expect(sent("project_close")).toHaveLength(0)
  })
})

const OTHER = "55555555-5555-5555-5555-555555555555"
const naming = { code: "write_failed" as const, detail: "naming" }

describe("Wrap up dialogs keep their review and results", { timeout: TEST_MS }, () => {
  it("archives only the checked sessions, all checked at first, and holds Archive with none checked", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const two = (destination: string) =>
      review(destination, { sessions: [{ sessionId: S1, files: [file("a1", destination)], keptBy: [], hold: null }, { sessionId: OTHER, files: [file("b1", destination)], keptBy: [], hold: null }] })
    const { sent } = host({ archive_destinations: () => [dest("loc-b", "Archive/Long-term", true)], project_wrap_up_archive_review: ({ destination }) => two(String(destination)) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    await waitFor(() => expect(within(dialog).getAllByRole("checkbox", { checked: true }).length).toBeGreaterThanOrEqual(2))
    const rows = () => within(dialog).getAllByRole("checkbox").filter((b) => b.getAttribute("aria-label") !== m.table_select_all({ count: 2 }))
    const confirm = () => within(dialog).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    expect(rows()).toHaveLength(2)
    await user.click(rows()[1]!)
    await waitFor(() => expect(rows()[1]).not.toBeChecked())
    await waitFor(() => expect(confirm()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(rows()[0]!)
    await waitFor(() => expect(rows()[0]).not.toBeChecked())
    await waitFor(() => expect(confirm()).toHaveAttribute("aria-disabled", "true"))
    expect(confirm()).toHaveAccessibleDescription(new RegExp(m.wrapup_choose_sessions()))
    await user.click(rows()[0]!)
    await waitFor(() => expect(confirm()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm())
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect((sent("project_close")[0]!.args.request as { archive: { sessions: string[] } }).archive.sessions).toHaveLength(1)
  })

  it("lists each file Archive moves, from where to where, before the confirm", async () => {
    const user = userEvent.setup()
    atStep("archive")
    host({ archive_destinations: () => [dest("loc-b", "Archive/Long-term", true)], project_wrap_up_archive_review: ({ destination }) => review(String(destination)) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect((await within(dialog).findAllByText("/Astro-T7/Captures/a1.fit")).length).toBeGreaterThan(0)
    expect(within(dialog).getByText("/loc-b/a1.fit")).toBeInTheDocument()
  })

  it("lists each file Move to Trash takes and the duplicate copy that stays, before the confirm", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const dupes: TrashReview = {
      ...trashReview,
      groups: [
        ...trashReview.groups,
        { group: "duplicate_copies", preselected: true, sizeBytes: 5, items: [{ id: "d", files: [path("/A/dup.fit")], sizeBytes: 5, kept: path("/A/keep.fit") }], refused: [] },
      ],
    }
    host({ project_trash_review: () => dupes })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect((await within(dialog).findAllByText("/A/r1.fit")).length).toBeGreaterThan(0)
    expect(within(dialog).getAllByText("/A/dup.fit").length).toBeGreaterThan(0)
    expect(within(dialog).getByText(m.wrapup_keeps_copy({ name: "/A/keep.fit" }))).toBeInTheDocument()
  })

  it("names each protected master in the Trash step so the user can adopt it first", async () => {
    const user = userEvent.setup()
    atStep("trash")
    host({ project_trash_review: () => ({ ...trashReview, protectedMasters: [path("/p/Processing/masterDark_300s.xisf")] }) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect(await within(dialog).findByText("/p/Processing/masterDark_300s.xisf")).toBeInTheDocument()
  })

  it("keeps the files Clean up left in place, with why, after the dialog closes", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    const { sent } = host({
      project_clean_up_review: () => cleanUpReview,
      project_clean_up: () => ({ results: [{ path: path("/p/Cygnus HOO/View/a.fit"), outcome: { outcome: "kept", reason: naming } }] }),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    await user.click(await within(dialog).findByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(await screen.findByText("/p/Cygnus HOO/View/a.fit")).toBeInTheDocument()
    expect(screen.getByText(m.project_reason_write_failed())).toBeInTheDocument()
  })

  it("keeps the files Move to Trash refused, with why, after the dialog closes", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const { sent } = host({ project_trash_review: () => trashReview, project_wrap_up_trash: () => ({ moved: [path("/A/r1.fit")], refused: [{ path: path("/A/r2.fit"), reason: naming }] }) })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    await user.click(await within(dialog).findByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_wrap_up_trash")).toHaveLength(1))
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(await screen.findByText("/A/r2.fit")).toBeInTheDocument()
    expect(screen.getByText(m.project_reason_write_failed())).toBeInTheDocument()
    expect(screen.getByText("/A/r1.fit")).toBeInTheDocument()
    expect(screen.getByRole("table", { name: m.wrapup_moved_to_trash({ count: 1 }) })).toBeInTheDocument()
  })
})

describe("Reopen on a locked Project (J12 S1)", { timeout: TEST_MS }, () => {
  it.each(["closed", "archived"] as const)("names why Reopen is refused on a %s Project, in state-neutral words", async (lifecycle) => {
    const user = userEvent.setup()
    const refused: WrapUpStatus["transitions"] = [
      { from: lifecycle, to: "open", trigger: "reopen", refusal: { kind: "reopen_off" } },
      { from: lifecycle, to: "archived", trigger: null, refusal: { kind: "forbidden" } },
    ]
    host({
      project_list: () => [{ ...summary, lifecycle }],
      project_wrap_up_status: () => ({ ...status, lifecycle, current: null, transitions: refused }),
    })
    renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.project_noun() }))
    const item = await screen.findByRole("menuitem", { name: m.wrapup_reopen() })
    expect(item).toHaveAttribute("aria-disabled", "true")
    expect(item).toHaveAccessibleDescription(m.wrapup_reopen_off())
    // The same words fit both states: neither names "closed".
    expect(m.wrapup_reopen_off()).not.toMatch(/closed|fechado/i)
    // A forbidden move is never offered.
    expect(screen.queryByRole("menuitem", { name: m.wrapup_action() })).toBeNull()
  })
})

describe("Reopen on a locked Project (J12 S1)", { timeout: TEST_MS }, () => {
  it.each(["closed", "archived"] as const)("names why Reopen is refused on a %s Project, in state-neutral words", async (lifecycle) => {
    const user = userEvent.setup()
    const refused: WrapUpStatus["transitions"] = [
      { from: lifecycle, to: "open", trigger: "reopen", refusal: { kind: "reopen_off" } },
      { from: lifecycle, to: "archived", trigger: null, refusal: { kind: "forbidden" } },
    ]
    host({
      project_list: () => [{ ...summary, lifecycle }],
      project_wrap_up_status: () => ({ ...status, lifecycle, current: null, transitions: refused }),
    })
    renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.project_noun() }))
    const item = await screen.findByRole("menuitem", { name: m.wrapup_reopen() })
    expect(item).toHaveAttribute("aria-disabled", "true")
    expect(item).toHaveAccessibleDescription(m.wrapup_reopen_off())
    // The same words fit both states: neither names "closed".
    expect(m.wrapup_reopen_off()).not.toMatch(/closed|fechado/i)
    // A forbidden move is never offered.
    expect(screen.queryByRole("menuitem", { name: m.wrapup_action() })).toBeNull()
  })
})

describe("History on an archived Project (J13 S12)", { timeout: TEST_MS }, () => {
  it("opens Activity scoped to the Project from the Project menu", async () => {
    const user = userEvent.setup()
    host({ project_list: () => [{ ...summary, lifecycle: "archived" }], project_wrap_up_status: () => ({ ...status, lifecycle: "archived", current: null }) })
    const { history } = renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.project_noun() }))
    await user.click(await screen.findByRole("menuitem", { name: m.activity_history() }))
    await waitFor(() => expect(history.location.pathname).toBe("/activity"))
    expect(history.location.search).toContain(`project=${P}`)
  })

  it("opens the same scoped Activity from the archived Project's own notice", async () => {
    const user = userEvent.setup()
    host({ project_list: () => [{ ...summary, lifecycle: "archived" }], project_wrap_up_status: () => ({ ...status, lifecycle: "archived", current: null }) })
    const { history } = renderAt(`/projects/${P}`)
    await user.click(await screen.findByRole("button", { name: m.activity_history() }))
    await waitFor(() => expect(history.location.pathname).toBe("/activity"))
    expect(history.location.search).toContain(`project=${P}`)
  })
})

describe("Wrap up Trash offers and the pending-change gate (PRJ-FR-14, PRJ-FR-15)", { timeout: TEST_MS }, () => {
  it("offers rejected frames, processing files and duplicate copies with counts and sizes, and shows a refused row's reason", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const offers: TrashReview = {
      ...trashReview,
      groups: [
        { group: "rejected_frames", preselected: true, sizeBytes: 20, items: [{ id: "r", files: [path("/A/r1.fit"), path("/A/r2.fit")], sizeBytes: 20, kept: null }], refused: [{ id: null, path: path("/A/r3.fit"), reason: { ...naming, nowAt: null } }] },
        { group: "processing_files", preselected: true, sizeBytes: 3000, items: [{ id: "p", files: [path("/p/Processing/a.xisf")], sizeBytes: 3000, kept: null }], refused: [] },
        { group: "duplicate_copies", preselected: true, sizeBytes: 5, items: [{ id: "d", files: [path("/B/dup.fit")], sizeBytes: 5, kept: path("/A/keep.fit") }], refused: [] },
      ],
    }
    host({ project_trash_review: () => offers })
    renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    const offer = (key: "wrapup_offer_rejected" | "wrapup_offer_processing" | "wrapup_offer_duplicates", count: number, bytes: number) => m[key]({ count, n: formatCount(count), size: formatBytes(bytes) })
    expect(await within(dialog).findByText(offer("wrapup_offer_rejected", 2, 20))).toBeInTheDocument()
    expect(within(dialog).getByText(offer("wrapup_offer_processing", 1, 3000))).toBeInTheDocument()
    expect(within(dialog).getByText(offer("wrapup_offer_duplicates", 1, 5))).toBeInTheDocument()
    expect(within(dialog).getByText("/A/r3.fit")).toBeInTheDocument()
    expect(within(dialog).getByText(m.project_reason_write_failed())).toBeInTheDocument()
  })

  it("holds Wrap up with 'Apply or discard 2 changes first' and a link that opens the View step (PRJ-AC-21)", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    status = { ...status, blocker: { blocker: "pending_changes", count: 2 } }
    host({ project_clean_up_review: () => cleanUpReview })
    const { history } = renderAt(`/projects/${P}`)
    const dialog = await openItem(user)
    expect(m.flow_wrapup_pending({ count: 2 })).toBe("Apply or discard 2 changes first")
    const proceed = await within(dialog).findByRole("button", { name: m.stepflow_proceed() })
    expect(proceed).toHaveAttribute("aria-disabled", "true")
    await waitFor(() => expect(proceed).toHaveAccessibleDescription(expect.stringContaining("Apply or discard 2 changes first")))
    await user.hover(proceed)
    await user.click(await screen.findByRole("link", { name: m.flow_wrapup_apply_or_discard() }))
    await waitFor(() => expect(history.location.search).toContain("stage=view"))
  })
})
