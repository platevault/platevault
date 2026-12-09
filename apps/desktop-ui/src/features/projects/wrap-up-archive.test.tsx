/**
 * Wrap up's Archive step over a mocked library host: an unusable Default
 * destination blocks Close project, the Project's own destination choice
 * survives leaving and reopening the Project, and the kept-View links the
 * archive repoints show their current and proposed targets (J28 S1a, S2, S4).
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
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

const P = "11111111-1111-1111-1111-111111111111"
const S1 = "22222222-2222-2222-2222-222222222222"
const OTHER = "55555555-5555-5555-5555-555555555555"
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
const status: WrapUpStatus = { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [recorded("clean_up"), recorded("trash")], current: "archive" }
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

const closeButton = () => screen.getByRole("button", { name: new RegExp(`^${m.stepflow_close_project()}`) })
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

describe("Wrap up Archive step", { timeout: TEST_MS }, () => {
  it("keeps the offline Default visible, names its refusal and disables Close project", async () => {
    const user = userEvent.setup()
    const offline = { code: "write_failed" as const, detail: "location 'Archive/NGC7000' is not online and writable" }
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true, "offline"), dest("loc-b", "Archive/Long-term", false)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination), destination === "loc-a" ? { sessions: [{ sessionId: S1, files: [file("a1", "loc-a")], keptBy: [], hold: offline }] } : {}),
    })
    renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_online() })
    expect(await screen.findByText(refusal)).toBeInTheDocument()
    expect(screen.getByRole("combobox", { name: m.wrapup_destination() })).toHaveTextContent(m.wrapup_destination_default({ name: "Archive/NGC7000" }))
    await waitFor(() => expect(closeButton()).toHaveAttribute("aria-disabled", "true"))
    expect(closeButton()).toHaveAccessibleDescription(new RegExp(refusal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))
    await user.click(closeButton())
    expect(sent("project_close")).toHaveLength(0)
    // Close without archiving stays the explicit way to close with nothing moved.
    expect(screen.getByRole("button", { name: new RegExp(m.wrapup_close_without_archive()) })).not.toHaveAttribute("aria-disabled", "true")
  })

  it("keeps the Project's own destination after leaving the Project and coming back, without changing the Default", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", false), dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    const { history } = renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    await waitFor(() => expect(sent("project_wrap_up_archive_review").map((c) => c.args.destination)).toContain("loc-b"))
    await user.click(screen.getByRole("combobox", { name: m.wrapup_destination() }))
    await user.click(await screen.findByRole("option", { name: "Archive/NGC7000" }))
    await waitFor(() => expect(sent("project_wrap_up_archive_review").map((c) => c.args.destination)).toContain("loc-a"))

    act(() => history.push("/projects"))
    await waitFor(() => expect(screen.queryByRole("combobox", { name: m.wrapup_destination() })).toBeNull())
    const before = sent("project_wrap_up_archive_review").length
    act(() => history.push(`/projects/${P}?stage=wrap-up&step=archive`))
    const field = await screen.findByRole("combobox", { name: m.wrapup_destination() })
    await waitFor(() => expect(field).toHaveTextContent("Archive/NGC7000"))
    expect(sent("project_wrap_up_archive_review").slice(before).map((c) => c.args.destination)).not.toContain("loc-b")
    expect(sent("archive_default_set")).toHaveLength(0)
  })

  it("doesn't blame a healthy destination for one session's naming error, and moves the other session", async () => {
    const naming = { code: "write_failed" as const, detail: "naming: frame has no IMAGETYP" }
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          sessions: [
            { sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: naming },
            { sessionId: OTHER, files: [file("b1", "Archive/NGC7000")], keptBy: [], hold: null },
          ],
        }),
    })
    renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    expect(await screen.findByText(m.project_reason_write_failed())).toBeInTheDocument()
    await waitFor(() => expect(closeButton()).not.toHaveAttribute("aria-disabled", "true"))
    expect(screen.queryByText(new RegExp(m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: "" }).replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))).toBeNull()
  })

  it("names an offline destination even when a session's source is offline too", async () => {
    const source = { code: "source_unavailable" as const, detail: "/Astro-T7/Captures/a1.fit is not online" }
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true, "offline")],
      project_wrap_up_archive_review: () => review("loc-a", { sessions: [{ sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: source }] }),
    })
    renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_online() })
    expect(await screen.findByText(refusal)).toBeInTheDocument()
    await waitFor(() => expect(closeButton()).toHaveAttribute("aria-disabled", "true"))
    expect(closeButton()).toHaveAccessibleDescription(new RegExp(refusal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))
    expect(sent("project_close")).toHaveLength(0)
  })

  it("closes with no archive after the user unticks every session on a healthy destination", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () => review("loc-a"),
    })
    renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    const box = await screen.findByRole("checkbox", { name: m.table_select_row({ name: "–" }) })
    expect(box).toBeChecked()
    await user.click(box)
    await waitFor(() => expect(closeButton()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(closeButton())
    const title = await screen.findByText(m.stepflow_close_project_title({ name: "Cygnus HOO" }))
    const confirm = title.closest<HTMLElement>("[role=dialog], [role=alertdialog]")!
    expect(sent("project_close")).toHaveLength(0)
    await user.click(within(confirm).getByRole("button", { name: m.stepflow_close_project() }))
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect(sent("project_close")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, archive: null })
  })

  it("lists each repointed View link with its current and proposed target", async () => {
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          sessions: [
            { sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: null },
            { sessionId: OTHER, files: [file("b1", "Archive/NGC7000")], keptBy: ["NGC 7000 Ha deep"], hold: null },
          ],
          links: [
            { projectId: P, project: "Cygnus HOO", generation: 1, seq: 1, assetId: "a1", link: path("/p/Cygnus HOO/View/a1.fit") },
            { projectId: "first-light", project: "NGC 7000 first light", generation: 2, seq: 3, assetId: "a1", link: path("/p/first light/View/a1.fit") },
          ],
        }),
    })
    renderAt(`/projects/${P}?stage=wrap-up&step=archive`)
    expect(await screen.findByText(m.wrapup_link_updates())).toBeInTheDocument()
    expect(await screen.findByText("/p/first light/View/a1.fit")).toBeInTheDocument()
    const row = screen.getByText("/p/Cygnus HOO/View/a1.fit").closest("tr")!
    expect(within(row).getByText("/Astro-T7/Captures/a1.fit")).toBeInTheDocument()
    expect(within(row).getByText("/Archive/NGC7000/a1.fit")).toBeInTheDocument()
    expect(screen.getByText(m.wrapup_link_current())).toBeInTheDocument()
    expect(screen.getByText(m.wrapup_link_proposed())).toBeInTheDocument()
  })
})
