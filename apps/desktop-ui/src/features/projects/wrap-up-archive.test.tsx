/**
 * Wrap up's Archive dialog over a mocked library host: a destination changed
 * and not confirmed is discarded on Escape and Cancel, a session's
 * own hold never blames a healthy destination, and an offline destination is
 * named even when a source is offline too (J28 S1a, S2).
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { ArchiveReview, NativePathWire, ProjectInputs_Serialize, ProjectSummary, Session, WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { sessionLabel } from "@/components/domain/session-label"
import { formatBytes } from "@/lib/format"
import { m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { resetCloseRuns } from "./close-run"
import { ProjectPage } from "./project-page"
import { ProjectsPage } from "./projects-page"
import { resetArchiveChoices } from "./wrap-up"
import { openWrapUp } from "./wrap-up.test-utils"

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
  heldFrames: [],
}
const recorded = (step: "clean_up" | "trash") => ({ step, outcome: "finished" as const, operationId: null, recordedAt: "2026-10-29T10:00:00Z" })
const status: WrapUpStatus = { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [recorded("clean_up"), recorded("trash")], current: "archive", transitions: [] }
const dest = (id: string, name: string, isDefault: boolean, availability = "available") => ({ location: { id, name, lifecycle: "active", availability }, isDefault })
const file = (assetId: string, root: string) => ({ assetId, from: path(`/Astro-T7/Captures/${assetId}.fit`), to: path(`/${root}/${assetId}.fit`), sizeBytes: 5 })

const VOLUME = { filesystem: "ext4", stableId: "uuid-t7", fileIdsStable: true, case: "sensitive" as const, normalization: "sensitive" as const }
const healthy: ArchiveReview["destinationCheck"] = { volume: VOLUME, identityMatches: true, freeBytes: 2_000_000, writability: { state: "writable" } }

function review(destination: string, over: Partial<ArchiveReview> = {}): ArchiveReview {
  return {
    projectId: P,
    destination,
    sessions: [{ sessionId: S1, files: [file("a1", destination)], keptBy: [], hold: null }],
    links: [],
    destinationCheck: healthy,
    destinationRefusal: null,
    digest: "d",
    emptyReason: null,
    ...over,
  }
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
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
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

const archiveButton = () => within(screen.getByRole("dialog", { name: m.wrapup_action() })).getByRole("button", { name: m.projects_wrap_up_archive_and_close() })
/** Opens Wrap up…, which resumes at Finish with Archive picked. */
async function openArchive() {
  return openWrapUp(userEvent.setup())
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

describe("Wrap up Archive dialog", { timeout: TEST_MS }, () => {
  it("discards a destination changed and not confirmed, on Escape and on Cancel", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", false), dest("loc-b", "Archive/Long-term", true)],
      project_wrap_up_archive_review: ({ destination }) => review(String(destination)),
    })
    renderAt(`/projects/${P}`)
    const defaultName = m.wrapup_destination_default({ name: "Archive/Long-term" })
    for (const dismiss of ["escape", "cancel"] as const) {
      const dialog = await openArchive()
      const field = await within(dialog).findByRole("combobox", { name: m.wrapup_destination() })
      await waitFor(() => expect(field).toHaveTextContent(defaultName))
      await user.click(field)
      await user.click(await screen.findByRole("option", { name: "Archive/NGC7000" }))
      await waitFor(() => expect(field).toHaveTextContent("Archive/NGC7000"))
      if (dismiss === "escape") await user.keyboard("{Escape}")
      else await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    }
    const dialog = await openArchive()
    await waitFor(() => expect(within(dialog).getByRole("combobox", { name: m.wrapup_destination() })).toHaveTextContent(defaultName))
    expect(sent("project_close")).toHaveLength(0)
    expect(sent("archive_default_set")).toHaveLength(0)
  })

  it("lists each session's own files from and to, and names the session beside each link it repoints", async () => {
    const S2 = "33333333-3333-3333-3333-333333333333"
    const keys: Record<string, string> = { [S1]: "night=2026-10-01|filter=Ha|exposure_s=300", [S2]: "night=2026-10-02|filter=OIII|exposure_s=300" }
    const sessionOf = (id: string) => ({ key: keys[id] ?? "", framing: null }) as unknown as Session
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      library_session: ({ sessionId }) => ({ detail: { summary: { session: sessionOf(String(sessionId)) } } }),
      project_wrap_up_archive_review: ({ destination }) =>
        review(String(destination), {
          sessions: [
            { sessionId: S1, files: [file("a1", String(destination))], keptBy: [], hold: null },
            { sessionId: S2, files: [file("b1", String(destination)), file("b2", String(destination))], keptBy: [], hold: null },
          ],
          links: [{ projectId: OTHER, project: "Sadr region", generation: 1, seq: 1, assetId: "b1", link: path("/Views/Sadr/b1.fit") }],
        }),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openArchive()
    const ha = sessionLabel(m, sessionOf(S1))
    const oiii = sessionLabel(m, sessionOf(S2))
    // Each session's row opens to its own files, from and to.
    const filesOf = (label: string) =>
      within(within(dialog).getByRole("table", { name: m.wrapup_archive_session_files({ session: label }) }))
        .getAllByRole("row")
        .slice(1)
        .map((row) => [within(row).getByRole("rowheader").textContent, row.textContent?.includes(`/loc-a/${row.textContent.match(/(\w+)\.fit/)?.[1]}.fit`)])
    await waitFor(() => expect(filesOf(oiii)).toEqual([["/Astro-T7/Captures/b1.fit", true], ["/Astro-T7/Captures/b2.fit", true]]))
    expect(filesOf(ha)).toEqual([["/Astro-T7/Captures/a1.fit", true]])
    expect(within(dialog).getByRole("button", { name: m.table_row_details({ name: oiii }) })).toHaveAttribute("aria-expanded", "true")
    const links = within(dialog).getByRole("table", { name: m.wrapup_link_updates() })
    const row = within(links).getByText("/Views/Sadr/b1.fit").closest("tr")!
    expect(within(row).getByText(oiii)).toBeInTheDocument()
  })

  it("names two sessions that share a label apart by their whole id, in the row and its files", async () => {
    // The two ids share their first eight characters.
    const S2 = `${S1.slice(0, 8)}-9999-9999-9999-999999999999`
    const twin = { key: "night=2026-10-01|filter=Ha|exposure_s=300", framing: null } as unknown as Session
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      library_session: () => ({ detail: { summary: { session: twin } } }),
      project_wrap_up_archive_review: ({ destination }) =>
        review(String(destination), {
          sessions: [
            { sessionId: S1, files: [file("a1", String(destination))], keptBy: [], hold: null },
            { sessionId: S2, files: [file("b1", String(destination))], keptBy: [], hold: null },
          ],
        }),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openArchive()
    const label = sessionLabel(m, twin)
    const named = (id: string) => `${label} · ${id}`
    const filesOf = (id: string) => within(within(dialog).getByRole("table", { name: m.wrapup_archive_session_files({ session: named(id) }) })).getAllByRole("rowheader").map((c) => c.textContent)
    await waitFor(() => expect(filesOf(S1)).toEqual(["/Astro-T7/Captures/a1.fit"]))
    expect(filesOf(S2)).toEqual(["/Astro-T7/Captures/b1.fit"])
    // The visible Session column says the same.
    const sessions = within(dialog).getByRole("table", { name: m.wrapup_choose_sessions() })
    expect(within(sessions).getByRole("rowheader", { name: named(S1) })).toBeInTheDocument()
    expect(within(sessions).getByRole("rowheader", { name: named(S2) })).toBeInTheDocument()
  })

  it("doesn't blame a healthy destination for one session's naming error, and archives the other session", async () => {
    const user = userEvent.setup()
    const naming = { code: "write_failed" as const, detail: "naming: frame has no IMAGETYP", nowAt: null }
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          sessions: [
            { sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: naming },
            { sessionId: OTHER, files: [file("b1", "Archive/NGC7000")], keptBy: [], hold: null },
          ],
        }),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    expect(await screen.findByText(m.project_reason_write_failed())).toBeInTheDocument()
    await waitFor(() => expect(archiveButton()).not.toHaveAttribute("aria-disabled", "true"))
    expect(screen.queryByText(new RegExp(m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: "" }).replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))).toBeNull()
    await user.click(archiveButton())
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect(sent("project_close")[0]!.args.request).toEqual({ projectId: P, desiredRevision: 4, archive: { destination: "loc-a", sessions: [OTHER], digest: "d", originals: "trash" } })
  })

  it("says why the review is empty when the Project has no sessions", async () => {
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () => review("loc-a", { sessions: [], emptyReason: { kind: "no_sessions" } }),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    expect(await screen.findByText("The Project has no sessions")).toBeInTheDocument()
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    expect(archiveButton()).toHaveAccessibleDescription(/The Project has no sessions/)
  })

  it("counts the sessions another Project keeps and those on hold when none can move", async () => {
    const held = { code: "write_failed" as const, detail: "naming", nowAt: null }
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          sessions: [
            { sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: ["Other"], hold: null },
            { sessionId: OTHER, files: [file("b1", "Archive/NGC7000")], keptBy: [], hold: held },
          ],
          emptyReason: { kind: "none_movable", kept: 1, held: 1 },
        }),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    expect(await screen.findByText("1 used by other Projects · 1 held")).toBeInTheDocument()
  })

  it("keeps the first session hold as the disabled button's description when no reason is given", async () => {
    const held = { code: "source_unavailable" as const, detail: "/Astro-T7/Captures/a1.fit is not online", nowAt: null }
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () => review("loc-a", { sessions: [{ sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: held }], emptyReason: null }),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    expect(archiveButton()).toHaveAccessibleDescription(new RegExp(m.reason_source_unavailable()))
  })

  it("shows a refused destination once and keeps it as the button's description", async () => {
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          sessions: [],
          destinationCheck: { ...healthy, writability: { state: "not_writable", detail: "Permission denied" } },
          destinationRefusal: { code: "write_failed", detail: "location 'Archive/NGC7000' is not writable: Permission denied", nowAt: null },
          emptyReason: { kind: "destination_refused" },
        }),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openArchive()
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_writable({ detail: "Permission denied" }) })
    expect(await within(dialog).findByText(refusal)).toBeInTheDocument()
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    expect(within(dialog).getAllByText(refusal)).toHaveLength(1)
    expect(archiveButton()).toHaveAccessibleDescription(new RegExp(refusal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))
  })

  it("reads the Project as Closing while Archive and close is still running", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () => review("loc-a"),
      project_close: () => new Promise(() => {}),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    await waitFor(() => expect(archiveButton()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(archiveButton())
    await waitFor(() => expect(sent("project_close")).toHaveLength(1))
    expect((await screen.findAllByText(m.status_closing())).length).toBeGreaterThan(0)
  })

  it("names an offline destination even when a session's source is offline too", async () => {
    const source = { code: "source_unavailable" as const, detail: "/Astro-T7/Captures/a1.fit is not online", nowAt: null }
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true, "offline")],
      project_wrap_up_archive_review: () => review("loc-a", { sessions: [{ sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: source }] }),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_online() })
    expect(await screen.findByText(refusal)).toBeInTheDocument()
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    expect(archiveButton()).toHaveAccessibleDescription(new RegExp(refusal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))
    expect(sent("project_close")).toHaveLength(0)
  })

  it("shows the empty archive location state and adds one in an overlay that keeps the Archive dialog", async () => {
    host({ archive_destinations: () => [] })
    const { history } = renderAt(`/projects/${P}`)
    const dialog = await openArchive()
    const add = await within(dialog).findByRole("button", { name: new RegExp(`^${m.storage_add_location()}`) })
    expect(within(dialog).getByRole("combobox", { name: m.wrapup_destination() })).toBeDisabled()
    expect(within(dialog).getByText(m.wrapup_no_archive_location())).toBeInTheDocument()
    // The Archive blocker names no Locations link: following it would close this dialog, and the overlay sits under the field.
    await userEvent.setup().hover(archiveButton())
    await waitFor(() => expect(document.querySelector("[data-preview]")).toHaveTextContent(m.wrapup_no_archive_location()))
    expect(screen.queryByRole("link", { name: m.common_locations() })).not.toBeInTheDocument()
    await userEvent.setup().click(add)
    expect(await screen.findByRole("dialog", { name: m.storage_add_location() })).toBeInTheDocument()
    expect(dialog).toBeInTheDocument()
    expect(history.location.pathname).toBe(`/projects/${P}`)
  })

  it("hides the volume rows while the destination is offline and unchecked", async () => {
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true, "offline")],
      project_wrap_up_archive_review: () => review("loc-a", { destinationCheck: { volume: VOLUME, identityMatches: null, freeBytes: null, writability: { state: "unknown", detail: "" } } }),
    })
    renderAt(`/projects/${P}`)
    const dialog = await openArchive()
    await within(dialog).findByText("Archive/NGC7000 can't take the archive: it isn't connected")
    expect(within(dialog).queryByText("Volume identity")).not.toBeInTheDocument()
    expect(within(dialog).queryByText("Not checked")).not.toBeInTheDocument()
  })

  it("shows the destination's volume, identity, free space against the checked sessions, and writability", async () => {
    host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () => review("loc-a"),
    })
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openArchive()
    expect(await within(dialog).findByText("ext4 · uuid-t7")).toBeInTheDocument()
    expect(within(dialog).getByText(m.wrapup_identity_matches())).toBeInTheDocument()
    expect(within(dialog).getByText(m.wrapup_free_needed({ free: formatBytes(2_000_000), needed: formatBytes(5) }))).toBeInTheDocument()
    expect(within(dialog).getAllByText(m.import_writable())).toHaveLength(2)
    await waitFor(() => expect(archiveButton()).not.toHaveAttribute("aria-disabled", "true"))
  })

  it("names an unwritable online destination beside a session's source hold, and sends no close", async () => {
    const source = { code: "source_unavailable" as const, detail: "/Astro-T7/Captures/a1.fit is not online", nowAt: null }
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          sessions: [
            { sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: [], hold: source },
            { sessionId: OTHER, files: [file("b1", "Archive/NGC7000")], keptBy: [], hold: null },
          ],
          destinationCheck: { ...healthy, writability: { state: "not_writable", detail: "Permission denied" } },
          destinationRefusal: { code: "write_failed", detail: "location 'Archive/NGC7000' is not writable: Permission denied", nowAt: null },
        }),
    })
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openArchive()
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_not_writable({ detail: "Permission denied" }) })
    expect(await within(dialog).findByText(refusal)).toBeInTheDocument()
    expect(within(dialog).getByText(m.import_not_writable())).toBeInTheDocument()
    expect(within(dialog).getByText(m.reason_source_unavailable())).toBeInTheDocument()
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    await userEvent.setup().click(archiveButton())
    expect(sent("project_close")).toHaveLength(0)
  })

  it("refuses an impostor volume at the destination's path, naming it", async () => {
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () =>
        review("loc-a", {
          destinationCheck: { ...healthy, identityMatches: false, freeBytes: null, writability: { state: "unknown", detail: "not checked" } },
          destinationRefusal: { code: "destination_changed", detail: "location 'Archive/NGC7000' is no longer the folder it was registered as", nowAt: null },
        }),
    })
    renderAt(`/projects/${P}?stage=wrap-up`)
    const dialog = await openArchive()
    const refusal = m.wrapup_destination_refused({ name: "Archive/NGC7000", reason: m.wrapup_destination_other_volume() })
    expect(await within(dialog).findByText(refusal)).toBeInTheDocument()
    expect(within(dialog).getByText(m.wrapup_identity_differs())).toBeInTheDocument()
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    expect(archiveButton()).toHaveAccessibleDescription(new RegExp(refusal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")))
    await userEvent.setup().click(archiveButton())
    expect(sent("project_close")).toHaveLength(0)
  })

  it.each([
    ["an empty review", []],
    ["every session held by another project", [{ sessionId: S1, files: [file("a1", "Archive/NGC7000")], keptBy: ["Other project"], hold: null }]],
  ])("keeps Archive disabled and sends no close for %s", async (_name, sessions) => {
    const { sent } = host({
      archive_destinations: () => [dest("loc-a", "Archive/NGC7000", true)],
      project_wrap_up_archive_review: () => review("loc-a", { sessions }),
    })
    renderAt(`/projects/${P}`)
    await openArchive()
    await waitFor(() => expect(sent("project_wrap_up_archive_review").length).toBeGreaterThan(0))
    await waitFor(() => expect(archiveButton()).toHaveAttribute("aria-disabled", "true"))
    await userEvent.setup().click(archiveButton())
    expect(sent("project_close")).toHaveLength(0)
  })
})
