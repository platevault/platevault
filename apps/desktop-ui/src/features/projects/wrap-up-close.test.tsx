/**
 * Wrap up… in the Project menu (D-W180): one guided dialog, no Wrap up ▾
 * dropdown and no Wrap up stage; the old stage link redirects. Finish offers
 * Archive, read Archive and close, or Close without archive, read Close
 * project, which closes with `archive: null` and leaves every file where it
 * is. Escape and Cancel send nothing, and Archive never closes without an
 * archive.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ArchiveReview, NativePathWire, ProjectInputs_Serialize, ProjectSummary, WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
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
const atArchive: WrapUpStatus = { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [recorded("clean_up"), recorded("trash")], current: "archive", transitions: [] }
const dest = { location: { id: "loc-a", name: "Archive/Long-term", lifecycle: "active", availability: "available" }, isDefault: true }
const file = { assetId: "a1", from: path("/Astro-T7/Captures/a1.fit"), to: path("/loc-a/a1.fit"), sizeBytes: 5 }

const VOLUME = { filesystem: "ext4", stableId: "uuid-t7", fileIdsStable: true, case: "sensitive" as const, normalization: "sensitive" as const }
const healthy: ArchiveReview["destinationCheck"] = { volume: VOLUME, identityMatches: true, freeBytes: 2_000_000, writability: { state: "writable" } }

function review(over: Partial<ArchiveReview> = {}): ArchiveReview {
  return { projectId: P, destination: "loc-a", sessions: [{ sessionId: S1, files: [file], keptBy: [], hold: null }], links: [], destinationCheck: healthy, destinationRefusal: null, digest: "d", emptyReason: null, ...over }
}

type Answer = (args: Record<string, unknown>) => unknown

function host(status: WrapUpStatus, answers: Record<string, Answer> = {}) {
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
      case "prepare_profiles":
      case "project_previous_items":
        return []
      case "archive_destinations":
        return [dest]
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
      case "project_wrap_up_archive_review":
        return review()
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

const closeChoice = () => screen.getByText(m.projects_wrap_up_close_without_archive())

describe("Wrap up in the Project header", { timeout: TEST_MS }, () => {
  it("is one Wrap up… item in the Project menu, with no Wrap up dropdown", async () => {
    const user = userEvent.setup()
    host(atArchive)
    renderAt(`/projects/${P}`)
    const trigger = await screen.findByRole("button", { name: m.project_noun() })
    expect(trigger.closest("header")).not.toBeNull()
    expect(screen.queryByRole("button", { name: m.wrapup_action() })).toBeNull()
    expect(screen.queryByRole("tab", { name: m.wrapup_action() })).toBeNull()
    await user.click(trigger)
    const items = within(await screen.findByRole("menu")).getAllByRole("menuitem")
    expect(items.map((i) => i.getAttribute("aria-label"))).toEqual([`${m.project_edit()}…`, `${m.project_duplicate()}…`, m.activity_history(), `${m.wrapup_action()}…`])
  })

  it("moves focus into the dialog, and Escape returns it to the Project menu", async () => {
    const user = userEvent.setup()
    host(atArchive)
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await waitFor(() => expect(screen.getByRole("button", { name: m.project_noun() })).toHaveFocus())
  })

  it("redirects the old Wrap up stage to the Project page", async () => {
    host(atArchive)
    const { history } = renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    await waitFor(() => expect(history.location.search).toBe(""))
    expect(history.location.pathname).toBe(`/projects/${P}`)
    expect(await screen.findByRole("button", { name: m.project_noun() })).toBeInTheDocument()
  })
})

describe("Wrap up Finish", { timeout: TEST_MS }, () => {
  it("offers Close without archive, with no settings, read Close project", async () => {
    const user = userEvent.setup()
    host(atArchive)
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await user.click(closeChoice())
    expect(within(dialog).queryByRole("combobox")).toBeNull()
    expect(within(dialog).queryByRole("table")).toBeNull()
    expect(within(dialog).getByRole("button", { name: m.stepflow_close_project() })).toBeInTheDocument()
  })

  it("closes the Project with no archive, exactly once", async () => {
    const user = userEvent.setup()
    const { sent } = host(atArchive, { project_close: () => ({ lifecycle: "closed", snapshot: null, archive: null }) })
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await user.click(closeChoice())
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_close_project() }))
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect(sent("project_close")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, archive: null })
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(sent("project_close")).toHaveLength(1)
  })

  it("keeps Close project's revision conflict inline with its reason and Retry, not a toast (J12 S1)", async () => {
    const user = userEvent.setup()
    const { sent } = host(atArchive, {
      project_close: () => {
        throw { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: 5, successors: [], window: null, correction: null }
      },
    })
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await user.click(closeChoice())
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_close_project() }))
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    // The refusal stays beside Close project with its reason and Retry: no toast carries it.
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(m.action_failure_conflict())
    expect(within(dialog).getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(document.querySelector("[data-slot=toast]")).toBeNull()
  })

  it("sends nothing on Escape or Cancel", async () => {
    const user = userEvent.setup()
    const { sent } = host(atArchive)
    renderAt(`/projects/${P}`)
    await openWrapUp(user)
    await user.click(closeChoice())
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    const dialog = await openWrapUp(user)
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(sent("project_close")).toHaveLength(0)
  })

  it("is not reachable before Finish: Wrap up resumes at Clean up", async () => {
    const user = userEvent.setup()
    host({ ...atArchive, records: [], current: "clean_up" }, { project_clean_up_review: () => ({ projectId: P, desiredRevision: 4, generation: 1, digest: "c", locations: [], entries: [] }) })
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await within(dialog).findByRole("button", { name: m.stepflow_proceed() })
    expect(within(dialog).queryByText(m.projects_wrap_up_close_without_archive())).toBeNull()
    expect(within(dialog).queryByRole("button", { name: m.stepflow_close_project() })).toBeNull()
  })

  it("never lets Archive close without an archive", async () => {
    const user = userEvent.setup()
    const { sent } = host(atArchive, { project_wrap_up_archive_review: () => review({ sessions: [] }) })
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    await within(dialog).findByText(m.wrapup_nothing_to_archive())
    const confirm = within(dialog).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await waitFor(() => expect(confirm).toHaveAttribute("aria-disabled", "true"))
    await user.click(confirm)
    expect(sent("project_close")).toHaveLength(0)
  })
})

describe("Wrap up while an Apply runs (RES-AC-07)", { timeout: TEST_MS }, () => {
  it("holds the step and names Apply as the running operation", async () => {
    const user = userEvent.setup()
    const running: WrapUpStatus = { ...atArchive, blocker: { blocker: "operation_running", kind: "apply" } }
    host(running)
    renderAt(`/projects/${P}`)
    const dialog = await openWrapUp(user)
    const proceed = await within(dialog).findByRole("button", { name: m.projects_wrap_up_archive_and_close() })
    await waitFor(() => expect(proceed).toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).getAllByText(/Apply is running on this Project/).length).toBeGreaterThan(0)
  })
})
