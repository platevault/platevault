/**
 * Wrap up's one menu (owner 2026-12-10, D-W owner menu): exactly Clean up,
 * Move to Trash and Archive; each opens its own dialog with only its
 * settings; Archive preselects the Default destination; confirm calls the
 * library with the chosen settings; Escape and Cancel change nothing.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ArchiveReview, CleanUpReview, NativePathWire, ProjectInputs_Serialize, ProjectSummary, TrashReview, WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { resetCloseRuns } from "./close-run"
import { ProjectPage } from "./project-page"
import { ProjectsPage } from "./projects-page"
import { resetArchiveChoices } from "./wrap-up"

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
}
const recorded = (step: "clean_up" | "trash") => ({ step, outcome: "finished" as const, operationId: null, recordedAt: "2026-10-29T10:00:00Z" })
let status: WrapUpStatus = { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [recorded("clean_up"), recorded("trash")], current: "archive" }
const atStep = (current: "clean_up" | "trash" | "archive") => {
  const order = ["clean_up", "trash"] as const
  status = { ...status, current, records: order.slice(0, ["clean_up", "trash", "archive"].indexOf(current)).map(recorded) }
}
const dest = (id: string, name: string, isDefault: boolean, availability = "available") => ({ location: { id, name, lifecycle: "active", availability }, isDefault })
const file = (assetId: string, root: string) => ({ assetId, from: path(`/Astro-T7/Captures/${assetId}.fit`), to: path(`/${root}/${assetId}.fit`), sizeBytes: 5 })

function review(destination: string, over: Partial<ArchiveReview> = {}): ArchiveReview {
  return { projectId: P, destination, sessions: [{ sessionId: S1, files: [file("a1", destination)], keptBy: [], hold: null }], links: [], digest: "d", ...over }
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
})

const cleanUpReview: CleanUpReview = {
  projectId: P,
  desiredRevision: 4,
  generation: 1,
  entries: [
    {
      path: path("/p/Cygnus HOO/View/a.fit"),
      kind: { kind: "placed", seq: 1, placement: { kind: "copy" } },
      sizeBytes: 10,
      preselected: true,
      otherProjects: [],
      retainedOriginal: { evidence: "missing" },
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

const menuButton = () => screen.getByRole("button", { name: m.wrapup_action() })
async function openItem(user: ReturnType<typeof userEvent.setup>, label: string) {
  await user.click(await screen.findByRole("button", { name: m.wrapup_action() }))
  await user.click(await screen.findByRole("menuitem", { name: `${label}…` }))
  return screen.findByRole("dialog", { name: label })
}

describe("Wrap up menu", { timeout: TEST_MS }, () => {
  it("offers exactly Clean up, Move to Trash and Archive in a keyboard menu, and no step strip", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    host({})
    renderAt(`/projects/${P}?stage=wrap-up`)
    const trigger = await screen.findByRole("button", { name: m.wrapup_action() })
    expect(screen.queryByRole("navigation", { name: m.wrapup_steps() })).toBeNull()
    trigger.focus()
    await user.keyboard("{Enter}")
    const menu = await screen.findByRole("menu")
    const items = within(menu).getAllByRole("menuitem")
    expect(items.map((i) => i.getAttribute("aria-label"))).toEqual([`${m.wrapup_clean_up()}…`, `${m.common_move_to_trash()}…`, `${m.wrapup_archive_title()}…`])
    // Not yet their turn: reachable, but disabled with what comes first.
    expect(items[1]).toHaveAttribute("aria-disabled", "true")
    expect(items[1]).toHaveAccessibleDescription(m.wrapup_after({ step: m.wrapup_clean_up() }))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull())
    expect(trigger).toHaveFocus()
  })

  it("opens Clean up with only which intermediates go, and confirms them", async () => {
    const user = userEvent.setup()
    atStep("clean_up")
    const { sent } = host({ project_clean_up_review: () => cleanUpReview, project_clean_up: () => ({ results: [] }) })
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openItem(user, m.wrapup_clean_up())
    expect(await within(dialog).findByText("/p/Cygnus HOO/View/a.fit")).toBeInTheDocument()
    expect(within(dialog).queryByRole("combobox")).toBeNull()
    expect(within(dialog).getByText(m.wrapup_entries_to_clean({ count: "1" }))).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.wrapup_clean_up() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ projectId: P, desiredRevision: 4, generation: 1, selected: [cleanUpReview.entries[0]!.path] })
  })

  it("opens Move to Trash with only what goes, and moves the ticked groups", async () => {
    const user = userEvent.setup()
    atStep("trash")
    const { sent } = host({ project_trash_review: () => trashReview, project_wrap_up_trash: () => ({ moved: [], refused: [] }) })
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openItem(user, m.common_move_to_trash())
    expect(await within(dialog).findByText(m.wrapup_files_to_trash({ count: "2" }))).toBeInTheDocument()
    expect(within(dialog).queryByRole("combobox")).toBeNull()
    await user.click(within(dialog).getByRole("button", { name: m.common_move_to_trash() }))
    await waitFor(() => expect(sent("project_wrap_up_trash")).toHaveLength(1))
    expect(sent("project_wrap_up_trash")[0]!.args.request).toEqual({ projectId: P, digest: "t", ticked: ["rejected_frames"] })
  })

  it("opens Archive with the Default destination preselected and the originals' fate, and archives there", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", false), dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openItem(user, m.wrapup_archive_title())
    expect(await within(dialog).findByRole("combobox", { name: m.wrapup_destination() })).toHaveTextContent(m.wrapup_destination_default({ name: "Archive/Long-term" }))
    expect(within(dialog).getByRole("combobox", { name: m.wrapup_originals() })).toHaveTextContent(m.common_move_to_trash())
    expect(within(dialog).getAllByRole("combobox")).toHaveLength(2)
    expect(within(dialog).queryByRole("checkbox")).toBeNull()
    expect(await within(dialog).findByText(m.wrapup_files_to_archive({ count: "1" }))).toBeInTheDocument()
    const confirm = within(dialog).getByRole("button", { name: m.wrapup_archive_title() })
    await waitFor(() => expect(confirm).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm)
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect(sent("project_close")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, archive: { destination: "loc-b", sessions: [S1], digest: "d" } })
  })

  it("changes nothing on Escape or Cancel", async () => {
    const user = userEvent.setup()
    atStep("archive")
    const { sent } = host({
      archive_destinations: () => [dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    renderAt(`/projects/${P}?stage=wrap-up`)
    let dialog = await openItem(user, m.wrapup_archive_title())
    await within(dialog).findByText(m.wrapup_files_to_archive({ count: "1" }))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    dialog = await openItem(user, m.wrapup_archive_title())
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
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openItem(user, m.wrapup_archive_title())
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_online() })
    expect(await within(dialog).findByText(refusal)).toBeInTheDocument()
    const confirm = within(dialog).getByRole("button", { name: m.wrapup_archive_title() })
    await waitFor(() => expect(confirm).toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm)
    expect(sent("project_close")).toHaveLength(0)
  })
})
