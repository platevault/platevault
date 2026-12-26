/**
 * Wrap up's Clean up dialog over a mocked library host: each row shows its
 * path, role, the other Projects that still reference its original, the
 * retained-original evidence on record and its bytes (J27 S4, 071 STO-FR-02).
 * A referenced copy is not ticked; a row with no retained original says so
 * and never claims one. Loading, a failed read and an empty View each read
 * plainly.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { CLEAN_UP_PROGRESS_EVENT, type CleanUpEntry, type CleanUpReport, type CleanUpReview, type NativePathWire, type ProjectInputs_Serialize, type ProjectSummary, type WrapUpStatus } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AppRoot } from "@/app/root"
import { m } from "@/lib/i18n"
import { formatBytes } from "@/lib/format"
import { createShellRouter } from "@/routes"
import { resetCloseRuns } from "./close-run"
import { ProjectPage } from "./project-page"
import { ProjectsPage } from "./projects-page"
import { resetArchiveChoices } from "./wrap-up"
import { openWrapUp } from "./wrap-up.test-utils"

const P = "11111111-1111-1111-1111-111111111111"
const SADR = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const TEST_MS = 30_000
const SHA = "ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12cd34ef56ab12"

const summary: ProjectSummary = { id: P, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const INPUTS: ProjectInputs_Serialize = {
  desired: { projectId: P, revision: 4, lifecycle: "open", settings: { mode: "copies", keywords: null, profileId: null, parent: path("/p") }, groups: [], sessions: [], captures: [] },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
  heldFrames: [],
}
const status: WrapUpStatus = { projectId: P, lifecycle: "open", desiredRevision: 4, blocker: null, records: [], current: "clean_up", transitions: [] }

const copy = (name: string, over: Partial<CleanUpEntry> = {}): CleanUpEntry => ({
  path: path(`View/Ha/${name}`),
  kind: { kind: "placed", seq: 1, placement: { kind: "copy" } },
  sizeBytes: 2048,
  otherProjects: [],
  // As Rust sends it: the path is already at its root.
  retainedOriginal: { evidence: "on_record", root: path("/Astro"), path: path(`/Astro/Captures/${name}`), sizeBytes: 2048, sha256: SHA },
  evidence: { identity: null, sha256: SHA, linkTarget: null },
  action: { action: "trash" },
  preselected: true,
  ...over,
})
const held = copy("Light_001.fits", { otherProjects: [{ projectId: SADR, name: "Sadr region" }], preselected: false })
const free = copy("Light_002.fits")
const leftover: CleanUpEntry = {
  path: path("View (previous)/notes.txt"),
  kind: { kind: "leftover", reason: "unticked_file" },
  sizeBytes: 8,
  otherProjects: [],
  retainedOriginal: { evidence: "missing" },
  evidence: { identity: null, sha256: null, linkTarget: null },
  action: { action: "trash" },
  preselected: false,
}
const edited: CleanUpEntry = {
  path: path("View (previous)/Ha/Light_003.fits"),
  kind: { kind: "leftover", reason: "changed_copy" },
  sizeBytes: 4096,
  otherProjects: [{ projectId: SADR, name: "Sadr region" }],
  retainedOriginal: { evidence: "placed_from", root: path("/Astro"), path: path("/Astro/Captures/Light_003.fits"), sizeBytes: 2048, sha256: SHA },
  evidence: { identity: null, sha256: null, linkTarget: null },
  action: { action: "trash" },
  preselected: false,
}
const review = (entries: CleanUpEntry[]): CleanUpReview => ({ projectId: P, desiredRevision: 4, generation: 1, digest: "c", locations: [], entries })
const link = copy("Light_004.fits", { kind: { kind: "placed", seq: 2, placement: { kind: "symlink" } }, preselected: false })

type Answer = (args: Record<string, unknown>) => unknown

function host(answers: Record<string, Answer>) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  const listeners = new Map<number, string>()
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") {
      listeners.set(fields.handler as number, fields.event as string)
      return fields.handler
    }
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
  const internals = (window as unknown as { __TAURI_INTERNALS__: { runCallback(id: number, data: unknown): void } }).__TAURI_INTERNALS__
  return {
    sent: (command: string) => calls.filter((c) => c.command === command),
    /** Delivers `payload` to every listener attached to `event`. */
    emit(event: string, payload: unknown) {
      for (const [id, name] of [...listeners]) if (name === event) internals.runCallback(id, { event, id, payload })
    },
  }
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/projects", component: ProjectsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/projects/$projectId", component: ProjectPage }),
  ]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
  return history
}

const original = { resizeObserver: globalThis.ResizeObserver, scrollIntoView: Element.prototype.scrollIntoView }
const URL_ = `/projects/${P}`
/** Opens Clean up from the Wrap up menu. */
async function openCleanUp() {
  const user = userEvent.setup()
  await openWrapUp(user)
}
const rowOf = (text: string) => screen.getByText(text).closest("tr")!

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

describe("Wrap up Clean up dialog", { timeout: TEST_MS }, () => {
  it("names the other Projects that use an entry's original and leaves that entry unticked", async () => {
    host({ project_clean_up_review: () => review([held, free]) })
    renderAt(URL_)
    await openCleanUp()
    const used = m.wrapup_cleanup_used_by({ count: 1, names: "Sadr region" })
    expect(await screen.findByText(used)).toBeInTheDocument()
    const heldRow = rowOf("View/Ha/Light_001.fits")
    expect(within(heldRow).getByText(used)).toBeInTheDocument()
    const heldBox = within(heldRow).getByRole("checkbox")
    expect(heldBox).not.toBeChecked()
    // The screen reader hears the reference with the row's checkbox.
    expect(heldBox).toHaveAccessibleName(m.table_select_row({ name: m.wrapup_cleanup_row_label({ path: "View/Ha/Light_001.fits", detail: used }) }))
    const freeRow = rowOf("View/Ha/Light_002.fits")
    expect(within(freeRow).getByText(m.wrapup_cleanup_no_references())).toBeInTheDocument()
    expect(within(freeRow).getByRole("checkbox")).toBeChecked()
    expect(screen.getByText(m.wrapup_cleanup_referenced_notice({ count: 1 }))).toBeInTheDocument()
  })

  it("shows the retained original on record, and says plainly when there is none", async () => {
    host({ project_clean_up_review: () => review([free, leftover]) })
    renderAt(URL_)
    await openCleanUp()
    const freeRow = await waitFor(() => rowOf("View/Ha/Light_002.fits"))
    // The path once, as supplied, and the whole digest.
    expect(within(freeRow).getAllByText("/Astro/Captures/Light_002.fits")).toHaveLength(1)
    expect(within(freeRow).queryByText(/\/Astro\/\/Astro/)).toBeNull()
    // The row shows a short digest; the whole one is the tooltip and what Copy puts on the clipboard.
    const digest = within(freeRow).getByText("SHA-256 ab12cd34…ef56ab12")
    expect(digest).toHaveAttribute("title", SHA)
    expect(within(freeRow).queryByText(SHA, { exact: false })).toBeNull()
    const copy = within(freeRow).getByRole("button", { name: "Copy SHA-256" })
    const written: string[] = []
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: (t: string) => (written.push(t), Promise.resolve()) } })
    await userEvent.click(copy)
    expect(written).toEqual([SHA])
    // The copy is announced once the write has succeeded, to the app's polite live region (WCAG 4.1.3).
    await waitFor(() => expect(document.querySelector("[data-live-announcer]")).toHaveTextContent(/^SHA-256 copied$/))
    // Keyboard activation copies the whole digest and announces it too.
    copy.focus()
    await userEvent.keyboard("{Enter}")
    expect(written).toEqual([SHA, SHA])
    await waitFor(() => expect(document.querySelector("[data-live-announcer]")).toHaveTextContent(/^SHA-256 copied$/))
    const leftRow = rowOf("View (previous)/notes.txt")
    expect(within(leftRow).getByText(m.wrapup_cleanup_original_missing())).toBeInTheDocument()
    expect(within(leftRow).queryByText(/SHA-256/)).toBeNull()
    expect(within(leftRow).getByRole("checkbox")).toHaveAccessibleName(
      m.table_select_row({ name: m.wrapup_cleanup_row_label({ path: "View (previous)/notes.txt", detail: m.wrapup_cleanup_original_missing() }) }),
    )
  })

  it("cuts a long original path in the middle, keeps the file name and shows the whole path on hover", async () => {
    const name = "Light_005_300s_-10C.fits"
    const whole = "/Astro/Captures/2026-10-04/Cygnus HOO/Ha/" + name
    const longEntry = copy(name, { retainedOriginal: { evidence: "on_record", root: path("/Astro"), path: path(whole), sizeBytes: 2048, sha256: SHA } })
    host({ project_clean_up_review: () => review([longEntry]) })
    renderAt(URL_)
    await openCleanUp()
    const row = await waitFor(() => rowOf("View/Ha/" + name))
    const cell = within(row).getByText("/Astro/Captures/2…a/Light_005_300s_-10C.fits")
    expect(cell).toHaveAttribute("title", whole)
    expect(within(row).queryByText(whole)).toBeNull()
  })

  it("names where an edited leftover was placed from without claiming it still matches", async () => {
    host({ project_clean_up_review: () => review([edited, leftover]) })
    renderAt(URL_)
    await openCleanUp()
    const editedRow = await waitFor(() => rowOf("View (previous)/Ha/Light_003.fits"))
    expect(within(editedRow).getByText(m.wrapup_cleanup_original_placed_from())).toBeInTheDocument()
    expect(within(editedRow).getByText("/Astro/Captures/Light_003.fits")).toBeInTheDocument()
    expect(within(editedRow).getByText("SHA-256 ab12cd34…ef56ab12")).toBeInTheDocument()
    expect(within(editedRow).getByText(m.wrapup_cleanup_used_by({ count: 1, names: "Sadr region" }))).toBeInTheDocument()
    expect(within(editedRow).queryByText(m.wrapup_cleanup_original_missing())).toBeNull()
    // A file the user added still says it has none.
    expect(within(rowOf("View (previous)/notes.txt")).getByText(m.wrapup_cleanup_original_missing())).toBeInTheDocument()
  })

  it("ticks and unticks a referenced entry from the keyboard", async () => {
    const user = userEvent.setup()
    host({ project_clean_up_review: () => review([held]) })
    renderAt(URL_)
    await openCleanUp()
    await screen.findByText("View/Ha/Light_001.fits")
    const box = within(rowOf("View/Ha/Light_001.fits")).getByRole("checkbox")
    box.focus()
    await user.keyboard(" ")
    expect(box).toBeChecked()
    await user.keyboard(" ")
    expect(box).not.toBeChecked()
  })

  it("groups the selection into the View and View (previous), then reviews what goes to the Trash, which links are deleted and what stays", async () => {
    const user = userEvent.setup()
    host({ project_clean_up_review: () => review([free, { ...link, preselected: true }, leftover]) })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    const view = within(dialog).getByRole("table", { name: m.dialog_group({ label: m.project_tab_view(), count: 2, size: formatBytes(4096) }) })
    const previous = within(dialog).getByRole("table", { name: m.dialog_group({ label: m.project_previous_title(), count: 1, size: formatBytes(8) }) })
    expect(within(view).getByText("View/Ha/Light_004.fits")).toBeInTheDocument()
    expect(within(previous).getByText("View (previous)/notes.txt")).toBeInTheDocument()
    const line = (label: string, count: number, bytes: number) => m.dialog_group({ label, count, size: formatBytes(bytes) })
    expect(within(dialog).getByText(line(m.wrapup_cleanup_review_trash(), 1, 2048))).toBeInTheDocument()
    expect(within(dialog).getByText(line(m.wrapup_cleanup_review_delete(), 1, 2048))).toBeInTheDocument()
    expect(within(dialog).getByText(line(m.wrapup_cleanup_review_stay(), 1, 8))).toBeInTheDocument()
    // Unticking a copy moves it to what stays; the review names the original each entry relies on.
    await user.click(within(rowOf("View/Ha/Light_002.fits")).getByRole("checkbox"))
    expect(within(dialog).getByText(line(m.wrapup_cleanup_review_trash(), 0, 0))).toBeInTheDocument()
    expect(within(dialog).getByText(line(m.wrapup_cleanup_review_stay(), 2, 2056))).toBeInTheDocument()
    await user.click(within(dialog).getByText(line(m.wrapup_cleanup_review_delete(), 1, 2048)))
    expect(within(dialog).getByText(m.wrapup_cleanup_original_path({ path: "/Astro/Captures/Light_004.fits" }))).toBeInTheDocument()
  })

  it("Inspect files reveals each group's own folder, the View through the Project and View (previous) under its folder", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_apply_preview: () => ({ projectFolder: path("/Astro/Processing/NGC 7000") }),
      project_view_reveal: () => "target",
      project_clean_up_review: () => review([free, leftover]),
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    const inspect = await within(dialog).findAllByRole("button", { name: m.wrapup_cleanup_inspect() })
    expect(inspect).toHaveLength(2)
    await user.click(inspect[0]!)
    await waitFor(() => expect(sent("project_view_reveal")).toHaveLength(1))
    await user.click(inspect[1]!)
    await waitFor(() => expect(sent("library_reveal")).toHaveLength(1))
    expect(sent("library_reveal")[0]!.args.path).toEqual(path("/Astro/Processing/NGC 7000/View (previous)"))
  })

  it("ticks each group on its own: selecting all of the View leaves View (previous) alone", async () => {
    const user = userEvent.setup()
    const { sent } = host({ project_clean_up_review: () => review([free, link, leftover]) })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    const view = within(dialog).getByRole("table", { name: m.dialog_group({ label: m.project_tab_view(), count: 2, size: formatBytes(4096) }) })
    await user.click(within(view).getByRole("checkbox", { name: m.table_select_all({ count: 2 }) }))
    expect(within(dialog).getByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_004.fits" }) })).toBeChecked()
    const notes = m.wrapup_cleanup_row_label({ path: "View (previous)/notes.txt", detail: m.wrapup_cleanup_original_missing() })
    expect(within(dialog).getByRole("checkbox", { name: m.table_select_row({ name: notes }) })).not.toBeChecked()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ selected: [path("View/Ha/Light_002.fits"), path("View/Ha/Light_004.fits")] })
  })

  it("never offers a copy with no original on record: it stays, with why, and is not sent", async () => {
    const user = userEvent.setup()
    const unproven = copy("Light_009.fits", { retainedOriginal: { evidence: "missing" } })
    const { sent } = host({ project_clean_up_review: () => review([free, unproven]) })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_009.fits")
    const name = m.wrapup_cleanup_row_label({ path: "View/Ha/Light_009.fits", detail: m.wrapup_cleanup_original_missing() })
    expect(within(dialog).getByRole("checkbox", { name: m.table_select_row({ name }) })).toHaveAttribute("aria-disabled", "true")
    const line = (label: string, count: number, bytes: number) => m.dialog_group({ label, count, size: formatBytes(bytes) })
    await user.click(within(dialog).getByText(line(m.wrapup_cleanup_review_stay(), 1, 2048)))
    expect(within(dialog).getByText(m.reason_kept_copy_unproven())).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ selected: [path("View/Ha/Light_002.fits")] })
  })

  it("shows what Clean up did on the next step, and reveals the folder that kept the files when a volume has no Trash", async () => {
    const user = userEvent.setup()
    let current: WrapUpStatus = status
    const { sent } = host({
      project_wrap_up_status: () => current,
      project_trash_review: () => ({ projectId: P, desiredRevision: 4, digest: "t", groups: [], protectedMasters: [] }),
      project_apply_preview: () => ({ projectFolder: path("/Astro/Processing/NGC 7000") }),
      project_clean_up_review: () => review([free, { ...leftover, preselected: true }]),
      project_clean_up: () => {
        current = { ...status, current: "trash", records: [{ step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" }] }
        return {
          record: { step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" },
          viewRemoved: true,
          results: [
            { path: path("View/Ha/Light_002.fits"), outcome: { outcome: "trashed" } },
            { path: path("View (previous)/notes.txt"), outcome: { outcome: "kept", reason: { code: "trash_unsupported", detail: "", nowAt: null } } },
          ],
        }
      },
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    const result = await within(dialog).findByRole("table", { name: m.wrapup_cleanup_done({ deleted: 0, trashed: 1, kept: 1 }) })
    expect(within(result).getByText("View (previous)/notes.txt").closest("tr")!.textContent).toContain(m.reason_trash_unsupported())
    // The View is gone; the kept file's own folder is the one revealed.
    await user.click(await within(dialog).findByRole("button", { name: m.ds_reveal_location() }))
    await waitFor(() => expect(sent("library_reveal")).toHaveLength(1))
    expect(sent("library_reveal")[0]!.args.path).toEqual(path("/Astro/Processing/NGC 7000/View (previous)"))
    expect(sent("project_view_reveal")).toHaveLength(0)
  })

  it("Keep files dismisses the refusal notice and sends nothing: the files stay (STO-FR-05, STO-AC-03)", async () => {
    const user = userEvent.setup()
    let current: WrapUpStatus = status
    const { sent } = host({
      project_wrap_up_status: () => current,
      project_trash_review: () => ({ projectId: P, desiredRevision: 4, digest: "t", groups: [], protectedMasters: [] }),
      project_apply_preview: () => ({ projectFolder: path("/Astro/Processing/NGC 7000") }),
      project_clean_up_review: () => review([free, { ...leftover, preselected: true }]),
      project_clean_up: () => {
        current = { ...status, current: "trash", records: [{ step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" }] }
        return {
          record: { step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" },
          viewRemoved: true,
          results: [{ path: path("View (previous)/notes.txt"), outcome: { outcome: "kept", reason: { code: "trash_unsupported", detail: "", nowAt: null } } }],
        }
      },
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    const title = m.wrapup_cleanup_done({ deleted: 0, trashed: 0, kept: 1 })
    await within(dialog).findByRole("table", { name: title })
    const before = sent("project_clean_up").length
    await user.click(within(dialog).getByRole("button", { name: m.wrapup_cleanup_keep_files() }))
    expect(within(dialog).queryByRole("table", { name: title })).not.toBeInTheDocument()
    expect(sent("project_clean_up")).toHaveLength(before)
    expect(sent("library_reveal")).toHaveLength(0)
  })

  it("counts an entry whose place was not proven apart, names where it was last known, and offers no Reveal for it", async () => {
    const user = userEvent.setup()
    const lastKnown = "/Astro/Processing/NGC 7000/View/Ha/Light_002.fits.platevault-trash-7-0/Light_002.fits"
    let current: WrapUpStatus = status
    const { sent } = host({
      project_wrap_up_status: () => current,
      project_trash_review: () => ({ projectId: P, desiredRevision: 4, digest: "t", groups: [], protectedMasters: [] }),
      project_apply_preview: () => ({ projectFolder: path("/Astro/Processing/NGC 7000") }),
      project_clean_up_review: () => review([free, { ...leftover, preselected: true }]),
      project_clean_up: () => {
        current = { ...status, current: "trash", records: [{ step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" }] }
        return {
          record: { step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" },
          viewRemoved: false,
          results: [
            {
              path: path("View/Ha/Light_001.fits"),
              outcome: { outcome: "uncertain", reason: { code: "trash_failed", detail: "what entered the Trash is not known", nowAt: null } },
            },
            {
              path: path("View/Ha/Light_002.fits"),
              outcome: { outcome: "uncertain", reason: { code: "put_back_failed", detail: `it could not be returned; last known at ${lastKnown}`, nowAt: null } },
            },
            { path: path("View (previous)/notes.txt"), outcome: { outcome: "kept", reason: { code: "stopped", detail: "", nowAt: null } } },
          ],
        }
      },
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    const result = await within(dialog).findByRole("table", { name: m.wrapup_cleanup_done_unproven({ deleted: 0, trashed: 0, kept: 1, unproven: 2 }) })
    const row = within(result).getByText("View/Ha/Light_002.fits").closest("tr")!.textContent
    expect(row).toContain(m.library_cleanup_uncertain())
    expect(row).toContain(m.reason_put_back_failed())
    expect(row).toContain(`last known at ${lastKnown}`)
    // An uncertain `trash_failed` is not a refusal: it reads as not confirmed, with its detail.
    const unconfirmed = within(result).getByText("View/Ha/Light_001.fits").closest("tr")!.textContent
    expect(unconfirmed).toContain("Location not proven · Trash outcome not confirmed · what entered the Trash is not known")
    expect(unconfirmed).not.toContain(m.reason_trash_failed())
    expect(within(dialog).queryByRole("button", { name: m.ds_reveal_location() })).toBeNull()
    expect(sent("library_reveal")).toHaveLength(0)
  })

  it("never offers a link with no original on record: it stays, with why, and is not sent", async () => {
    const user = userEvent.setup()
    const lost = { ...link, retainedOriginal: { evidence: "missing" as const } }
    const { sent } = host({ project_clean_up_review: () => review([free, lost]) })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_004.fits")
    const name = m.wrapup_cleanup_row_label({ path: "View/Ha/Light_004.fits", detail: m.wrapup_cleanup_original_missing() })
    expect(within(dialog).getByRole("checkbox", { name: m.table_select_row({ name }) })).toHaveAttribute("aria-disabled", "true")
    const line = (label: string, count: number, bytes: number) => m.dialog_group({ label, count, size: formatBytes(bytes) })
    expect(within(dialog).getByText(line(m.wrapup_cleanup_review_delete(), 0, 0))).toBeInTheDocument()
    await user.click(within(dialog).getByText(line(m.wrapup_cleanup_review_stay(), 1, 2048)))
    expect(within(dialog).getByText(m.wrapup_cleanup_link_unproven())).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ selected: [path("View/Ha/Light_002.fits")] })
  })

  it("keeps each processed entry on the page with its outcome once Clean up runs", async () => {
    const user = userEvent.setup()
    const { sent } = host({
      project_clean_up_review: () => review([free, link, copy("Light_005.fits")]),
      project_clean_up: () => ({
        record: { step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" },
        viewRemoved: false,
        results: [
          { path: path("View/Ha/Light_002.fits"), outcome: { outcome: "trashed" } },
          { path: path("View/Ha/Light_004.fits"), outcome: { outcome: "deleted" } },
          { path: path("View/Ha/Light_005.fits"), outcome: { outcome: "kept", reason: { code: "source_unavailable", detail: "" } } },
        ],
      }),
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    await user.click(within(dialog).getByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_004.fits" }) }))
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    // What it did stays on the page once the dialog closes.
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    const result = await screen.findByRole("table", { name: m.wrapup_cleanup_done({ deleted: 1, trashed: 1, kept: 1 }) })
    const outcome = (file: string) => within(result).getByText(file).closest("tr")!.textContent
    expect(outcome("View/Ha/Light_002.fits")).toContain(m.wrapup_cleanup_outcome_trashed())
    expect(outcome("View/Ha/Light_004.fits")).toContain(m.wrapup_cleanup_outcome_deleted())
    expect(outcome("View/Ha/Light_005.fits")).toContain(m.reason_source_unavailable())
  })

  it("deletes 38 of 40 links and keeps the two that changed, each with why, sending nothing to the Trash (STO-AC-25)", async () => {
    const user = userEvent.setup()
    const links = Array.from({ length: 40 }, (_, i) => {
      const name = `Light_${String(i).padStart(3, "0")}.fits`
      return { name, entry: copy(name, { kind: { kind: "placed", seq: i, placement: { kind: "symlink" } }, preselected: true }) }
    })
    const changed = new Set([links[3]!.name, links[17]!.name])
    const { sent } = host({
      project_clean_up_review: () => review(links.map((l) => l.entry)),
      project_clean_up: () => ({
        record: { step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" },
        viewRemoved: false,
        results: links.map(({ name }) => ({
          path: path(`View/Ha/${name}`),
          outcome: changed.has(name) ? { outcome: "kept", reason: { code: "destination_changed", detail: "", nowAt: null } } : { outcome: "deleted" },
        })),
      }),
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_000.fits")
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ selected: expect.arrayContaining([path("View/Ha/Light_039.fits")]) })
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    const result = await screen.findByRole("table", { name: m.wrapup_cleanup_done({ deleted: 38, trashed: 0, kept: 2 }) })
    for (const name of changed) expect(within(result).getByText(`View/Ha/${name}`).closest("tr")!.textContent).toContain(m.reason_destination_changed())
  })

  it("never offers a blocked copy that still has its original on record: not ticked, not selected all, not sent", async () => {
    const user = userEvent.setup()
    const drifted = copy("Light_010.fits", { preselected: false, action: { action: "blocked", reason: { code: "kept_copy_unproven", detail: "the original could not be verified", nowAt: null } } })
    const { sent } = host({ project_clean_up_review: () => review([free, drifted]) })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_010.fits")
    const blockedBox = () => within(rowOf("View/Ha/Light_010.fits")).getByRole("checkbox")
    expect(blockedBox()).toHaveAttribute("aria-disabled", "true")
    const view = within(dialog).getByRole("table", { name: m.dialog_group({ label: m.project_tab_view(), count: 2, size: formatBytes(4096) }) })
    // The one offered row starts ticked, so the first click clears it and the second selects every selectable row.
    const all = within(view).getByRole("checkbox", { name: m.table_select_all({ count: 1 }) })
    await user.click(all)
    await user.click(all)
    expect(blockedBox()).not.toBeChecked()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(sent("project_clean_up")).toHaveLength(1))
    expect(sent("project_clean_up")[0]!.args.request).toMatchObject({ selected: [path("View/Ha/Light_002.fits")] })
  })

  it("offers nothing from the previous review while a reopened review verifies again, then only what passed", async () => {
    const user = userEvent.setup()
    const drifted = { ...free, preselected: false, action: { action: "blocked" as const, reason: { code: "kept_copy_unproven" as const, detail: "changed", nowAt: null } } }
    let release: (value: CleanUpReview) => void = () => undefined
    let reads = 0
    const { sent } = host({
      project_clean_up_review: () => {
        reads += 1
        return reads === 1 ? review([free]) : new Promise<CleanUpReview>((resolve) => (release = resolve))
      },
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    expect(await within(dialog).findByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_002.fits" }) })).toBeChecked()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    const reopened = await openWrapUp(user)
    await waitFor(() => expect(reads).toBe(2))
    // The second review is still hashing: the first one's ticked row is not offered and nothing can be sent.
    expect((await within(reopened).findAllByText(m.common_loading())).length).toBeGreaterThan(0)
    expect(within(reopened).queryByText("View/Ha/Light_002.fits")).toBeNull()
    expect(within(reopened).queryByRole("checkbox")).toBeNull()
    await user.click(within(reopened).getByRole("button", { name: m.stepflow_proceed() }))
    expect(sent("project_clean_up")).toHaveLength(0)
    release(review([drifted]))
    const row = await waitFor(() => rowOf("View/Ha/Light_002.fits"))
    expect(within(row).getByRole("checkbox")).toHaveAttribute("aria-disabled", "true")
    expect(within(row).getByRole("checkbox")).not.toBeChecked()
  })

  it("offers nothing when a reopened review fails to verify again", async () => {
    const user = userEvent.setup()
    let reads = 0
    const { sent } = host({
      project_clean_up_review: () => {
        reads += 1
        return reads === 1 ? review([free]) : Promise.reject({ code: "persistence_failure", message: "catalog unreadable", retry: "retry" })
      },
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    expect(await within(dialog).findByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_002.fits" }) })).toBeChecked()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    const reopened = await openWrapUp(user)
    expect(await within(reopened).findByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(within(reopened).queryByText("View/Ha/Light_002.fits")).toBeNull()
    expect(within(reopened).queryByRole("checkbox")).toBeNull()
    await user.click(within(reopened).getByRole("button", { name: m.stepflow_proceed() }))
    expect(sent("project_clean_up")).toHaveLength(0)
  })

  it("offers nothing from an earlier review after leaving the Project and coming back, while the new review verifies", async () => {
    const user = userEvent.setup()
    const drifted = { ...free, preselected: false, action: { action: "blocked" as const, reason: { code: "kept_copy_unproven" as const, detail: "changed", nowAt: null } } }
    let release: (value: CleanUpReview) => void = () => undefined
    let reads = 0
    const { sent } = host({
      project_clean_up_review: () => {
        reads += 1
        return reads === 1 ? review([free]) : new Promise<CleanUpReview>((resolve) => (release = resolve))
      },
    })
    // One query client for the whole visit, as the app has above its router.
    const history = renderAt(URL_)
    const dialog = await openWrapUp(user)
    expect(await within(dialog).findByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_002.fits" }) })).toBeChecked()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    act(() => history.push("/projects"))
    await waitFor(() => expect(screen.queryByRole("button", { name: m.project_noun() })).toBeNull())
    act(() => history.push(URL_))
    const reopened = await openWrapUp(user)
    await waitFor(() => expect(reads).toBe(2))
    expect(within(reopened).queryByText("View/Ha/Light_002.fits")).toBeNull()
    expect(within(reopened).queryByRole("checkbox")).toBeNull()
    await user.click(within(reopened).getByRole("button", { name: m.stepflow_proceed() }))
    expect(sent("project_clean_up")).toHaveLength(0)
    release(review([drifted]))
    const row = await waitFor(() => rowOf("View/Ha/Light_002.fits"))
    expect(within(row).getByRole("checkbox")).toHaveAttribute("aria-disabled", "true")
    expect(within(row).getByRole("checkbox")).not.toBeChecked()
  })

  it("offers nothing from the refused review while a conflict re-verifies, and carries no ticks into the new one", async () => {
    const user = userEvent.setup()
    const other = copy("Light_005.fits")
    let release: (value: CleanUpReview) => void = () => undefined
    let reads = 0
    const { sent } = host({
      project_clean_up_review: () => {
        reads += 1
        return reads === 1 ? review([free, other]) : new Promise<CleanUpReview>((resolve) => (release = resolve))
      },
      project_clean_up: () => {
        throw { code: "conflict", retry: "review", successors: [] }
      },
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    const otherBox = await within(dialog).findByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_005.fits" }) })
    // Untick one row, so a carried selection would differ from the new review's own preselection.
    await user.click(otherBox)
    expect(otherBox).not.toBeChecked()
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    await waitFor(() => expect(reads).toBe(2))
    // The re-verification is pending: nothing from the refused review is offered or sent.
    await waitFor(() => expect(within(dialog).queryAllByRole("checkbox")).toHaveLength(0))
    expect(within(dialog).queryByText("View/Ha/Light_002.fits")).toBeNull()
    const before = sent("project_clean_up").length
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    expect(sent("project_clean_up")).toHaveLength(before)
    release(review([free, other]))
    // The new review starts from its own preselection: the earlier untick is not carried over.
    expect(await within(dialog).findByRole("checkbox", { name: m.table_select_row({ name: "View/Ha/Light_005.fits" }) })).toBeChecked()
  })

  it("says so when the View has nothing left to clean up", async () => {
    host({ project_clean_up_review: () => review([]) })
    renderAt(URL_)
    await openCleanUp()
    expect(await screen.findByText(m.wrapup_offer_view_none())).toBeInTheDocument()
  })

  it("shows how many rows Clean up has handled while it runs, and stops once it settles (STO-FR-05)", async () => {
    const user = userEvent.setup()
    let settle: (report: CleanUpReport) => void = () => undefined
    const { emit } = host({
      project_clean_up_review: () => review([free, link]),
      project_clean_up: () => new Promise<CleanUpReport>((resolve) => (settle = resolve)),
    })
    renderAt(URL_)
    const dialog = await openWrapUp(user)
    await screen.findByText("View/Ha/Light_002.fits")
    await user.click(within(dialog).getByRole("button", { name: m.stepflow_proceed() }))
    const progress = (done: number, total: number, projectId = P) => act(() => emit(CLEAN_UP_PROGRESS_EVENT, { projectId, done, total }))
    expect(screen.queryByText(/Cleaning up:/)).toBeNull()
    progress(0, 1)
    expect(await screen.findByText(m.wrapup_cleanup_progress({ done: "0", total: "1" }))).toBeInTheDocument()
    // Another Project's Clean up is not this one's.
    progress(5, 9, SADR)
    expect(screen.queryByText(m.wrapup_cleanup_progress({ done: "5", total: "9" }))).toBeNull()
    progress(1, 1)
    expect(await screen.findByText(m.wrapup_cleanup_progress({ done: "1", total: "1" }))).toBeInTheDocument()
    settle({ record: { step: "clean_up", outcome: "finished", operationId: null, recordedAt: "2026-12-11T10:00:00Z" }, viewRemoved: false, results: [{ path: path("View/Ha/Light_002.fits"), outcome: { outcome: "trashed" } }] })
    await waitFor(() => expect(screen.queryByText(/Cleaning up:/)).toBeNull())
  })

  it("shows loading while the review is on its way, and a failed read with Retry", async () => {
    let fail = true
    let release: (value: CleanUpReview) => void = () => undefined
    host({
      project_clean_up_review: () => {
        if (fail) {
          fail = false
          return Promise.reject({ code: "persistence_failure", message: "catalog unreadable", retry: "retry" })
        }
        return new Promise<CleanUpReview>((resolve) => (release = resolve))
      },
    })
    const user = userEvent.setup()
    renderAt(URL_)
    await openCleanUp()
    const retry = await screen.findByRole("button", { name: m.verb_retry() })
    await user.click(retry)
    expect((await screen.findAllByText(m.common_loading())).length).toBeGreaterThan(0)
    release(review([free]))
    expect(await screen.findByText("View/Ha/Light_002.fits")).toBeInTheDocument()
  })
})
