/**
 * The composed shell over the real providers and router (astro-plan-iczs2):
 * boot reads the library's startup state, navigation reaches only registered
 * routes, the keyboard model (spec 063 FR-042), the palette and the More
 * menu sharing one descriptor, counters opening the affected rows (D-W92,
 * D-W144), failures staying visible with Retry, the status live region and
 * the native Quit confirmation.
 */
import { QueryObserver } from "@tanstack/react-query"
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest"
import type { Issue, IssueView, LocationState, NativeQuitRequest, ScanOperation, ScanProgressEvent } from "@/api/ipc"
import { NATIVE_QUIT_CONFIRM_EVENT, REMINDER_OPEN_EVENT, type ReminderOpen, SCAN_PROGRESS_EVENT } from "@/api/ipc"
import { createQueryClient, libraryKey } from "@/api/query"
import { d } from "@/app/catalogue/dev-copy"
import { SessionReview } from "@/features/review/review-workspace"
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible"
import { footprintsQuery } from "@/features/settings/queries"
import { endWalk } from "@/features/settings/walk"
import { commandsSent, reviewHost as createReviewHost, SESSION_ID } from "@/features/review/__fixtures__/review-host"
import { createAppRouter, createShellRouter } from "@/routes"
import { setSingleKeyShortcuts } from "./preferences"
import { AppRoot } from "./root"
import { resetStartupUpdateCheckForTests } from "./shell"
import { closePanel } from "./ui-state"
import { m } from "@/lib/i18n"

// DataTable (the keyboard help) measures its room and keeps rows in view; jsdom has neither.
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

const PROJECT = "7a1e8f52-9c1d-4c5e-8a43-2f0d1c9b6e11"

function issue(fields: Partial<Issue> & Pick<Issue, "id" | "kind" | "severity" | "page" | "owner">): Issue {
  return { fingerprint: fields.id, count: 1, bytes: null, name: null, dismissable: true, ...fields }
}

const ISSUES: IssueView = {
  issues: [
    issue({ id: "needs-target", kind: "needs-target", severity: "warning", count: 3, page: { kind: "sessions" }, owner: { kind: "library" } }),
    issue({ id: "previous", kind: "previous-review", severity: "warning", count: 2, name: "Cygnus HOO", page: { kind: "project", id: PROJECT }, owner: { kind: "project", id: PROJECT } }),
    issue({ id: "offline", kind: "location-offline", severity: "danger", name: "Astro-T7", page: { kind: "locations" }, owner: { kind: "location", id: "loc-2" } }),
  ],
  dismissed: [],
  counts: { danger: 1, warning: 2, info: 0 },
  pages: [
    { severity: "warning", page: { kind: "sessions" }, count: 3, rows: 3 },
    { severity: "warning", page: { kind: "project", id: PROJECT }, count: 2, rows: 2 },
    { severity: "danger", page: { kind: "locations" }, count: 1, rows: 1 },
  ],
  pageRows: [
    { page: { kind: "sessions" }, rows: 3 },
    { page: { kind: "project", id: PROJECT }, rows: 2 },
    { page: { kind: "locations" }, rows: 1 },
  ],
}

function location(id: string, availability: "available" | "offline"): LocationState {
  return {
    location: {
      id,
      name: id,
      path: { display: `/Volumes/${id}`, encoded: id } as never,
      role: "captures",
      identity: {} as never,
      decisionRevision: 1,
      availability,
      freeBytes: null,
      usedBytes: null,
      lowSpace: null,
      lastObservedAt: null,
      lifecycle: "active",
      volumeKind: "local" as never,
    },
    failure: null,
  }
}

interface TauriInternals {
  __TAURI_INTERNALS__: { runCallback: (id: number, message: unknown) => void }
}

/** The window's own status bar; the design-system page shows specimens of it too. */
function windowStatusBar(): HTMLElement {
  const bar = screen.getAllByRole("contentinfo", { name: m.status_bar() }).find((footer) => !footer.closest("main"))
  if (!bar) throw new Error("no window status bar")
  return bar
}

/** The library host as the webview sees it: its commands, the event plugin, and `emit` to attached listeners. */
function libraryHost(answers: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  const listeners = new Map<number, string>()
  const calls: string[] = []
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") {
      listeners.set(fields.handler as number, fields.event as string)
      return fields.handler
    }
    if (command === "plugin:event|unlisten") return null
    calls.push(command)
    const answer = answers[command]
    if (answer) return answer(fields)
    if (command === "library_setup_state") return "finished"
    if (command === "library_issues") return ISSUES
    if (command === "library_list_locations") return [location("Astro-T7", "offline"), location("Captures", "available")]
    if (command === "library_list_operations") return []
    return null
  })
  const internals = (window as unknown as TauriInternals).__TAURI_INTERNALS__
  return {
    calls,
    emit(event: string, payload: unknown) {
      for (const [id, name] of [...listeners]) if (name === event) internals.runCallback(id, { event, id, payload })
    },
    /** How many listeners are attached to `event`. */
    listening(event: string): number {
      return [...listeners.values()].filter((name) => name === event).length
    },
  }
}

/** How long counts must hold still to count as settled. */
const QUIET_MS = 300

/** Wait until `read` returns the same counts across one quiet window, so no read is still on its way. */
async function quiet(read: () => unknown): Promise<void> {
  for (;;) {
    const before = JSON.stringify(read())
    await act(() => new Promise((resolve) => setTimeout(resolve, QUIET_MS)))
    if (JSON.stringify(read()) === before) return
  }
}

/** A test page titled by its path, with a text field, a page search, and a plain button to open the palette from. */
function testPage(path: string) {
  return () => (
    <>
      <h1>{`page ${path}`}</h1>
      <input aria-label="Notes" />
      <input aria-label="Filter" data-page-search="" />
      <button type="button">Opener</button>
    </>
  )
}

/** The shell's own router over test pages and, optionally, a live Review surface. */
function renderShell(paths: string[], at: string, review = false) {
  const history = createMemoryHistory({ initialEntries: [at] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    ...(review ? [createRoute({ getParentRoute: () => appWindow, path: "/review", component: () => <SessionReview sessionId={SESSION_ID} onFinished={() => {}} readOnly={null} /> })] : []),
    ...paths.map((path) => createRoute({ getParentRoute: () => appWindow, path, component: testPage(path) })),
    createRoute({
      getParentRoute: () => appWindow,
      path: "/broken",
      component: () => {
        throw new Error("render failed")
      },
    }),
  ]
  render(<AppRoot router={createShellRouter(history, pages)} client={createQueryClient()} />)
  return { history }
}

function announcer(): HTMLElement {
  const region = windowStatusBar().querySelector<HTMLElement>("[data-status-announcer]")
  if (!region) throw new Error("no status live region")
  return region
}

function scan(id: string, locationId: string, state: ScanOperation["state"]): ScanOperation {
  const progress = { discovered: 1, metadataRead: 0, unsupported: 0, unreadable: 0, completeDirectories: 0 }
  return { id, locationId, state, progress, issues: [], completeScopes: [], incompleteScopes: [], startedAt: "2026-10-29T08:00:00Z", finishedAt: null }
}

function scanEvent(operationId: string, locationId: string, state: ScanProgressEvent["state"]): ScanProgressEvent {
  const progress = { discovered: 1, metadataRead: 0, unsupported: 0, unreadable: 0, completeDirectories: 0 }
  return { operationId, revision: 2, locationId, state, progress, completeScopes: [], incompleteScopes: [] }
}

const PERSISTENCE_FAILURE = { code: "persistence_failure", retry: "retry", successors: [] }

async function openPalette(user: ReturnType<typeof userEvent.setup>) {
  await user.keyboard("{Control>}k{/Control}")
  return screen.findByRole("dialog", { name: m.palette_title() })
}

async function closePalette(user: ReturnType<typeof userEvent.setup>) {
  await user.keyboard("{Escape}")
  await waitFor(() => expect(screen.queryByRole("dialog", { name: m.palette_title() })).toBeNull())
}

afterEach(() => {
  // Unmount while the IPC mock still answers the listeners' detach.
  cleanup()
  clearMocks()
  closePanel()
  // Leaving setup opens the orientation walk, whose state outlives the render.
  endWalk()
  setSingleKeyShortcuts(true)
})

describe("boot", () => {
  it("loads the app router, reads the startup state and fills the window", async () => {
    const host = libraryHost()
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)

    expect(await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    const status = windowStatusBar()
    // Settings › Locations is registered, so the locations line is a link to it.
    await waitFor(() => expect(status.querySelector("[data-status-locations]")).toHaveTextContent(m.status_bar_locations_online({ online: 1, total: 2 })))
    // The error's owning page (Settings › Locations) is registered, so the errors counter links to it too.
    expect(within(status).getByRole("button", { name: m.status_bar_errors({ count: 1 }) })).toBeInTheDocument()
    // Sessions is registered, so the warnings counter links to it.
    expect(within(status).getByRole("button", { name: m.status_bar_warnings({ count: 2 }) })).toBeInTheDocument()
    await waitFor(() => expect(host.calls).toEqual(expect.arrayContaining(["library_issues", "library_list_locations", "library_native_menu_set_labels"])))
    // What the window shows at start is not news.
    expect(announcer()).toHaveTextContent("")
    // Running work opens Activity, which is registered: the bar reads the scans.
    await waitFor(() => expect(host.calls).toContain("library_list_operations"))
  })

  it("opens /calibration through the app router and reads the masters list", async () => {
    const host = libraryHost({ calibration_list_inputs: () => [] })
    const history = createMemoryHistory({ initialEntries: ["/calibration"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)

    // An unregistered path lands on the not-found page, which has no such heading.
    expect(await screen.findByRole("heading", { level: 1, name: m.nav_calibration() })).toBeInTheDocument()
    await waitFor(() => expect(host.calls).toContain("calibration_list_inputs"))
  })

  it("reads each status query once per refresh", async () => {
    const host = libraryHost()
    renderShell(["/", "/sessions", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    await waitFor(() => expect(within(windowStatusBar()).getByRole("button", { name: m.status_bar_warnings({ count: 2 }) })).toBeInTheDocument())
    const reads = () => ({ issues: host.calls.filter((call) => call === "library_issues").length, locations: host.calls.filter((call) => call === "library_list_locations").length })
    // Every refresher's listener is attached and its first read is done: the counts stop changing.
    await waitFor(() => expect(host.listening(SCAN_PROGRESS_EVENT)).toBeGreaterThan(0))
    await quiet(reads)
    const before = reads()
    act(() => host.emit(SCAN_PROGRESS_EVENT, scanEvent("scan-1", "Captures", "completed")))
    await waitFor(() => expect(reads().issues).toBeGreaterThan(before.issues))
    await quiet(reads)
    expect(reads()).toEqual({ issues: before.issues + 1, locations: before.locations + 1 })
  })

  it("refetches the per-location footprints when a scan settles that the page never saw running", async () => {
    let answer = [{ locationId: "loc-1", frameCount: 1234, footprintBytes: 61_000_000_000 }]
    const host = libraryHost({ library_location_footprints: () => answer })
    const client = createQueryClient()
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={client} />)
    const observer = new QueryObserver(client, footprintsQuery())
    const stop = observer.subscribe(() => {})
    try {
      await waitFor(() => expect(observer.getCurrentResult().data).toEqual(answer))
      await waitFor(() => expect(host.listening(SCAN_PROGRESS_EVENT)).toBeGreaterThan(0))
      const reads = () => host.calls.filter((call) => call === "library_location_footprints").length
      await quiet(reads)
      answer = [{ locationId: "loc-1", frameCount: 2222, footprintBytes: 72_000_000_000 }]
      act(() => host.emit(SCAN_PROGRESS_EVENT, scanEvent("scan-9", "Captures", "completed")))
      await waitFor(() => expect(observer.getCurrentResult().data).toEqual(answer))
    } finally {
      stop()
    }
  })

  it("shows an unregistered page inside the one window, which stays mounted when the user moves on", async () => {
    const user = userEvent.setup()
    libraryHost()
    // The palette path: Home is not among these pages, so not-found offers the palette (with Home it offers Home).
    const router = createShellRouter(createMemoryHistory({ initialEntries: ["/"] }), (appWindow) => [createRoute({ getParentRoute: () => appWindow, path: "/settings/about", component: testPage("/settings/about") })])
    render(<AppRoot router={router} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { level: 1, name: m.shell_not_found_title() })).toBeInTheDocument()
    const bar = windowStatusBar()
    const search = screen.getByRole("button", { name: m.shell_not_found_search_action() })
    await user.click(search)
    await screen.findByRole("dialog", { name: m.palette_title() })
    // Escape closes without navigating and gives focus back to its opener.
    await closePalette(user)
    await waitFor(() => expect(search).toHaveFocus())
    expect(screen.getByRole("heading", { level: 1, name: m.shell_not_found_title() })).toBeInTheDocument()

    await user.click(search)
    const again = await screen.findByRole("dialog", { name: m.palette_title() })
    await user.click(within(again).getByRole("option", { name: m.palette_settings_destination({ name: m.settings_about() }) }))
    expect(await screen.findByRole("heading", { level: 1, name: "page /settings/about" })).toBeInTheDocument()
    expect(windowStatusBar()).toBe(bar)
  })

  it("offers Go home on not-found once Home is registered, and opens it", async () => {
    const user = userEvent.setup()
    libraryHost()
    render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/no-such-page"] }))} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { level: 1, name: m.shell_not_found_title() })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.shell_not_found_search_action() })).toBeNull()
    await user.click(screen.getByRole("button", { name: m.shell_not_found_home() }))
    expect(await screen.findByRole("heading", { level: 1, name: m.nav_home() })).toBeInTheDocument()
  })

  it("keeps a failed library read visible with Retry, and announces it", async () => {
    const user = userEvent.setup()
    let fail = true
    libraryHost({
      library_issues: () => {
        if (fail) throw PERSISTENCE_FAILURE
        return ISSUES
      },
    })
    renderShell(["/"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const status = windowStatusBar()
    expect(await within(status).findByRole("group", { name: m.status_bar_issues_failed() })).toHaveTextContent(m.status_bar_issues_failed())
    await waitFor(() => expect(announcer()).toHaveTextContent(m.status_bar_issues_failed()))
    fail = false
    await user.click(within(status).getByRole("button", { name: `${m.verb_retry()}: ${m.status_bar_issues_failed()}` }))
    expect(await within(status).findByRole("img", { name: m.status_bar_errors({ count: 1 }) })).toBeInTheDocument()
    await waitFor(() => expect(announcer()).toHaveTextContent(`${m.status_bar_errors({ count: 1 })} and ${m.status_bar_warnings({ count: 2 })}`))
  })

  it("announces a scan that finished, once Activity is registered", async () => {
    let running = true
    const host = libraryHost({ library_list_operations: () => (running ? [scan("scan-1", "Captures", "running")] : [scan("scan-1", "Captures", "completed")]) })
    renderShell(["/", "/activity"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    await waitFor(() => expect(host.calls).toContain("library_list_operations"))
    await waitFor(() => expect(within(windowStatusBar()).getByRole("img", { name: m.status_bar_errors({ count: 1 }) })).toBeInTheDocument())
    running = false
    act(() => host.emit(SCAN_PROGRESS_EVENT, scanEvent("scan-1", "Captures", "completed")))
    await waitFor(() => expect(announcer()).toHaveTextContent(m.status_bar_scan_finished({ name: "Captures" })))
  })

  it("shows a page that fails to render inside the window, with Retry", async () => {
    libraryHost()
    renderShell(["/"], "/broken")
    expect(await screen.findByRole("heading", { level: 1, name: m.shell_error_title() })).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    expect(windowStatusBar()).toBeInTheDocument()
  })

  it("asks before a native Quit that would interrupt work, and keeps a failed answer visible", async () => {
    const user = userEvent.setup()
    const host = libraryHost({
      library_native_quit_answer: () => {
        throw PERSISTENCE_FAILURE
      },
    })
    renderShell(["/"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const request: NativeQuitRequest = { requestId: "quit-7", work: { imports: 1, indexes: 0, applies: [] } }
    await waitFor(() => {
      act(() => host.emit(NATIVE_QUIT_CONFIRM_EVENT, request))
      expect(screen.getByRole("alertdialog")).toBeInTheDocument()
    })
    const dialog = screen.getByRole("alertdialog")
    await user.click(within(dialog).getByRole("button", { name: m.shell_quit_app() }))
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument()
    expect(host.calls).toContain("library_native_quit_answer")
  })

  it("opens tonight's Targets when the start-up reminder is clicked", async () => {
    let kept: ReminderOpen | null = null
    const host = libraryHost({
      library_reminder_open_take: () => {
        const open = kept
        kept = null
        return open
      },
    })
    const { history } = renderShell(["/", "/targets"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    await waitFor(() => expect(host.listening(REMINDER_OPEN_EVENT)).toBeGreaterThan(0))
    kept = { page: "targetsTonight" }
    act(() => host.emit(REMINDER_OPEN_EVENT, null))
    expect(await screen.findByRole("heading", { level: 1, name: "page /targets" })).toBeInTheDocument()
    expect(history.location.pathname).toBe("/targets")
    expect(history.location.search).toBe("")
  })

  it("opens a click made before the listener attached", async () => {
    let kept: ReminderOpen | null = { page: "targetsTonight" }
    libraryHost({
      library_reminder_open_take: () => {
        const open = kept
        kept = null
        return open
      },
    })
    renderShell(["/", "/targets"], "/")
    expect(await screen.findByRole("heading", { level: 1, name: "page /targets" })).toBeInTheDocument()
  })
})

describe("first-run routing", () => {
  it("sends a library that has not started setup to Setup without drawing Home first", async () => {
    let answer: (state: string) => void = () => {}
    const host = libraryHost({ library_setup_state: () => new Promise((resolve) => (answer = resolve)) })
    const history = createMemoryHistory({ initialEntries: ["/"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    await waitFor(() => expect(host.calls).toContain("library_setup_state"))
    await quiet(() => host.calls.length)
    expect(host.calls).not.toContain("home_dashboard")
    act(() => answer("not_started"))
    await waitFor(() => expect(history.location.pathname).toBe("/setup"))
    expect(await screen.findByRole("button", { name: m.setup_start_scan() })).toBeInTheDocument()
    // Setup has no defer exit: finishing is the only way out (owner ruling 2026-12-10).
    expect(screen.queryByRole("button", { name: /set up later|configurar mais tarde/i })).toBeNull()
    expect(host.calls).not.toContain("home_dashboard")
  })

  it.each(["finished", "deferred"])("never redirects a %s library", async (state) => {
    const host = libraryHost({ library_setup_state: () => state })
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    expect(host.calls).toContain("library_setup_state")
    await quiet(() => host.calls.length)
    expect(history.location.pathname).toBe("/design-system")
  })

  it("never redirects while the setup state can't be read", async () => {
    libraryHost({
      library_setup_state: () => {
        throw new Error("transport failed")
      },
    })
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    expect(history.location.pathname).toBe("/design-system")
  })

  it("leaves a not-started library where it is while no Setup route is registered", async () => {
    libraryHost({ library_setup_state: () => "not_started" })
    const { history } = renderShell(["/"], "/")
    expect(await screen.findByRole("heading", { level: 1, name: "page /" })).toBeInTheDocument()
    expect(history.location.pathname).toBe("/")
  })

  it("waits for a fresh read before acting on a cached not-started state", async () => {
    let state = "not_started"
    const host = libraryHost({ library_setup_state: () => state })
    const client = createQueryClient()
    client.setQueryData(libraryKey("librarySetupState"), "not_started")
    state = "finished"
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={client} />)
    expect(await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    expect(host.calls).toContain("library_setup_state")
    await quiet(() => history.location.pathname)
    expect(history.location.pathname).toBe("/design-system")
  })
})

describe("startup update check (J17 S1, astro_plan-iqxyc)", () => {
  beforeEach(resetStartupUpdateCheckForTests)
  const PREFERENCES = { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true, automaticUpdateChecks: false, releaseCandidates: true }

  it("asks the host for the startup check once, with the stored update preferences", async () => {
    const sent: Record<string, unknown>[] = []
    const host = libraryHost({
      library_preferences: () => ({ preferences: PREFERENCES, fallbacks: [] }),
      library_update_check_on_startup: (args) => {
        sent.push(args)
        return null
      },
    })
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    await waitFor(() => expect(sent).toEqual([{ automatic: false, includeCandidates: true }]))
    await quiet(() => host.calls.length)
    expect(sent).toHaveLength(1)
  })

  it("never asks before setup is finished", async () => {
    const host = libraryHost({ library_setup_state: () => "not_started", library_preferences: () => ({ preferences: PREFERENCES, fallbacks: [] }) })
    const history = createMemoryHistory({ initialEntries: ["/"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    await waitFor(() => expect(history.location.pathname).toBe("/setup"))
    await quiet(() => host.calls.length)
    expect(host.calls).not.toContain("library_update_check_on_startup")
  })
})

describe("in-app update offer (J17 S1, astro_plan-iqxyc)", () => {
  const AVAILABLE = { phase: "available", version: "0.7.0", body: "Faster scans.", error: null }
  const INAPP = { version: "0.7.0", channel: "in-app" }
  const answers = (offer: unknown, over: Record<string, (args: Record<string, unknown>) => unknown> = {}) => ({
    library_update_status: () => AVAILABLE,
    library_update_offer: () => offer,
    ...over,
  })

  it("shows an in-app offer with its notes outside Settings, and Later dismisses it without installing", async () => {
    const user = userEvent.setup()
    const host = libraryHost(answers(INAPP))
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    expect(await screen.findByText(m.updates_available({ version: "0.7.0" }))).toBeInTheDocument()
    expect(screen.getByText("Faster scans.")).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: m.updates_later_action() }))
    await waitFor(() => expect(screen.queryByText(m.updates_available({ version: "0.7.0" }))).toBeNull())
    expect(host.calls).not.toContain("library_update_install_now")
    expect(host.calls).not.toContain("library_update_install_on_quit")
  })

  it("shows nothing when a system notification carries the offer", async () => {
    const host = libraryHost(answers({ version: "0.7.0", channel: "system" }))
    const history = createMemoryHistory({ initialEntries: ["/design-system"] })
    render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
    expect(await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    await waitFor(() => expect(host.calls).toContain("library_update_offer"))
    expect(screen.queryByText(m.updates_available({ version: "0.7.0" }))).toBeNull()
  })
})

describe("navigation", () => {
  it("lists only registered pages in the source list, the palette and Help", async () => {
    const user = userEvent.setup()
    libraryHost()
    renderShell(["/", "/sessions"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const nav = screen.getByRole("navigation", { name: m.shell_nav_main() })
    expect(within(nav).getAllByRole("link").map((link) => link.textContent)).toEqual([m.nav_home(), expect.stringContaining(m.nav_sessions())])
    expect(screen.queryByRole("navigation", { name: m.shell_nav_utilities() })).toBeNull()

    const palette = await openPalette(user)
    const options = within(palette).getAllByRole("option").map((option) => option.textContent)
    expect(options).toEqual(expect.arrayContaining([m.nav_home(), m.nav_sessions()]))
    expect(options).not.toContain(m.nav_projects())
    await closePalette(user)
    // The palette hands the focus back to whatever held it before, and on a slow run that was the page's first field
    // (the shell moves focus there once the page settles). A key typed into a field is text, not a shortcut, so leave it.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur()

    await user.keyboard("?")
    const help = await screen.findByRole("dialog", { name: m.shortcuts_title() })
    expect(within(help).getByText(m.shortcuts_go_to({ name: m.nav_sessions() }))).toBeInTheDocument()
    expect(within(help).queryByText(m.shortcuts_go_to({ name: m.nav_projects() }))).toBeNull()
  })

  it("opens the keyboard help from a key pressed in the palette while it closes, but not one being composed", async () => {
    const user = userEvent.setup()
    libraryHost()
    renderShell(["/", "/sessions"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    // Hold the palette's exit animation open: Base UI keeps it, with aria-modal and the focus inside it, until it ends.
    let finish = () => {}
    const exit = { finished: new Promise<void>((resolve) => (finish = resolve)), effect: { getTiming: () => ({ duration: 100, iterations: 1 }) } }
    const getAnimations = function (this: Element) {
      return this.matches("[data-palette][data-closed]") ? [exit] : []
    }
    Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: getAnimations })
    try {
      await openPalette(user)
      await user.keyboard("{Escape}")
      const closing = await waitFor(() => {
        const palette = document.querySelector<HTMLElement>("[data-palette][data-closed]")
        if (!palette) throw new Error("the palette is not closing")
        return palette
      })
      expect(closing).toHaveAttribute("aria-modal", "true")
      const field = within(closing).getByRole("combobox")
      field.focus()
      fireEvent.keyDown(field, { key: "?", isComposing: true })
      fireEvent.keyDown(field, { key: "?", keyCode: 229 })
      expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull()
      await user.keyboard("?")
      expect(await screen.findByRole("dialog", { name: m.shortcuts_title() })).toBeInTheDocument()
    } finally {
      finish()
      delete (Element.prototype as { getAnimations?: unknown }).getAnimations
    }
  })

  it("keeps ? in a text field beside a closed disclosure", async () => {
    const user = userEvent.setup()
    libraryHost()
    renderShell(["/", "/sessions"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    render(
      <Collapsible data-testid="disclosure">
        <input aria-label="beside the disclosure" />
        <CollapsibleTrigger>More</CollapsibleTrigger>
        <CollapsibleContent>Hidden</CollapsibleContent>
      </Collapsible>
    )
    expect(screen.getByTestId("disclosure")).toHaveAttribute("data-closed")
    const field = screen.getByRole("textbox", { name: "beside the disclosure" })
    await user.click(field)
    await user.keyboard("?")
    expect(field).toHaveValue("?")
    expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull()
  })

  it("fires no single-key shortcut for a key pressed during IME composition", async () => {
    libraryHost()
    renderShell(["/", "/sessions"], "/")
    const heading = await screen.findByRole("heading", { level: 1, name: "page /" })
    fireEvent.keyDown(heading, { key: "?", isComposing: true })
    fireEvent.keyDown(heading, { key: "?", keyCode: 229 })
    expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull()
  })

  it("keeps shortcuts working with focus on an aria-disabled button, which cancels its own keydowns", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const button = document.createElement("button")
    button.setAttribute("aria-disabled", "true")
    button.addEventListener("keydown", (e) => e.preventDefault())
    document.body.append(button)
    try {
      button.focus()
      await user.keyboard("?")
      expect(await screen.findByRole("dialog", { name: m.shortcuts_title() })).toBeInTheDocument()
    } finally {
      button.remove()
    }
    expect(history.location.pathname).toBe("/")
  })

  it("still lets a handled key stop the shortcuts", async () => {
    libraryHost()
    renderShell(["/", "/sessions"], "/")
    const heading = await screen.findByRole("heading", { level: 1, name: "page /" })
    heading.addEventListener("keydown", (e) => e.preventDefault())
    fireEvent.keyDown(heading, { key: "?" })
    expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull()
  })

  it("opens a page by its G key with single-key shortcuts on, never while typing in a field", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })

    await user.click(screen.getByRole("textbox", { name: "Notes" }))
    await user.keyboard("{Control>}g{/Control}p?")
    expect(history.location.pathname).toBe("/")
    expect(screen.getByRole("textbox", { name: "Notes" })).toHaveValue("p?")
    expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull()

    await user.click(screen.getByRole("button", { name: "Opener" }))
    await user.keyboard("{Control>}g{/Control}p")
    await waitFor(() => expect(history.location.pathname).toBe("/projects"))
    expect(await screen.findByRole("heading", { level: 1, name: "page /projects" })).toBeInTheDocument()
  })

  it("lets G then P reach Projects while the real Review capture handler is mounted", async () => {
    const user = userEvent.setup()
    mockIPC(createReviewHost().handle)
    const { history } = renderShell(["/", "/projects"], "/review", true)
    const display = await screen.findByRole("button", { name: m.review_display() })
    display.focus()
    await user.keyboard("{Control>}g{/Control}p")
    await waitFor(() => expect(history.location.pathname).toBe("/projects"))
    expect(await screen.findByRole("heading", { level: 1, name: "page /projects" })).toBeInTheDocument()
  })

  it("keeps G then P in Review's open Display menu for its typeahead: the menu moves to Grid and nothing navigates", async () => {
    const user = userEvent.setup()
    mockIPC(createReviewHost().handle)
    const { history } = renderShell(["/", "/projects"], "/review", true)
    await user.click(await screen.findByRole("button", { name: m.review_display() }))
    const menu = await screen.findByRole("menu")
    const grid = screen.getByRole("menuitemradio", { name: m.review_view_grid() })
    await user.keyboard("g")
    await waitFor(() => expect(grid).toHaveAttribute("data-highlighted"))
    await user.keyboard("p")
    expect(history.location.pathname).toBe("/review")
    expect(menu).toBeInTheDocument()
    expect(grid).toHaveAttribute("data-highlighted")
  })

  it("drops a G pressed before Display opens: Escape out of the menu, then P marks the frame and stays in Review", async () => {
    const user = userEvent.setup()
    const host = createReviewHost()
    mockIPC(host.handle)
    const { history } = renderShell(["/", "/projects"], "/review", true)
    const display = await screen.findByRole("button", { name: m.review_display() })
    display.focus()
    await user.keyboard("{Control>}g{/Control}")
    await user.click(display)
    await screen.findByRole("menu")
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull())
    await user.keyboard("p")
    await waitFor(() => expect(commandsSent(host, "pix_session_review_mark")).toHaveLength(1))
    expect(history.location.pathname).toBe("/review")
  })

  it("leaves G then P to a focused listbox option or combobox", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const listbox = document.createElement("div")
    listbox.setAttribute("role", "listbox")
    listbox.setAttribute("aria-label", "Choices")
    const option = document.createElement("div")
    option.setAttribute("role", "option")
    option.tabIndex = 0
    option.textContent = "Projects"
    listbox.append(option)
    const combobox = document.createElement("div")
    combobox.setAttribute("role", "combobox")
    combobox.setAttribute("aria-label", "Pick")
    combobox.tabIndex = 0
    document.body.append(listbox, combobox)
    try {
      act(() => option.focus())
      await user.keyboard("{Control>}g{/Control}p")
      expect(history.location.pathname).toBe("/")
      // With the listbox gone, a combobox that is not a text field still keeps its keys.
      listbox.remove()
      act(() => combobox.focus())
      await user.keyboard("{Control>}g{/Control}p")
      expect(history.location.pathname).toBe("/")
    } finally {
      listbox.remove()
      combobox.remove()
    }
  })

  it("keeps Review's V for typing: gpv in a field neither navigates nor changes the view", async () => {
    const user = userEvent.setup()
    mockIPC(createReviewHost().handle)
    const { history } = renderShell(["/", "/projects"], "/review", true)
    await screen.findByRole("button", { name: m.review_display() })
    const field = document.createElement("input")
    document.body.append(field)
    await user.click(field)
    await user.keyboard("{Control>}g{/Control}pv")
    expect(field).toHaveValue("pv")
    expect(history.location.pathname).toBe("/review")
    expect(document.querySelector("[data-frame-thumbnails]")).toBeNull()
    field.remove()
  })

  it("clears a pending G when Review handles V, so P then marks the frame", async () => {
    const user = userEvent.setup()
    const host = createReviewHost()
    mockIPC(host.handle)
    const { history } = renderShell(["/", "/projects"], "/review", true)
    const display = await screen.findByRole("button", { name: m.review_display() })
    display.focus()
    const thumbs = () => document.querySelector("[data-frame-thumbnails]")
    const before = thumbs() !== null
    await user.keyboard("{Control>}g{/Control}v")
    await waitFor(() => expect(thumbs() !== null).not.toBe(before))
    await user.keyboard("p")
    await waitFor(() => expect(commandsSent(host, "pix_session_review_mark")).toHaveLength(1))
    expect(history.location.pathname).toBe("/review")
  })

  it("leaves Ctrl+A, Alt+2 and Escape to Review after a pending G", async () => {
    const user = userEvent.setup()
    mockIPC(createReviewHost({ marked: 2 }).handle)
    const { history } = renderShell(["/", "/projects"], "/review", true)
    const display = await screen.findByRole("button", { name: m.review_display() })
    const rows = () => document.querySelectorAll("[data-workspace-list] tbody tr[data-row], [data-workspace-list] [data-frame-item]").length
    // Review opens on Unreviewed: the 4 frames not yet marked.
    await waitFor(() => expect(rows()).toBe(4))
    const status = () => screen.getByRole("group", { name: m.review_status_line() }).textContent ?? ""
    display.focus()
    await user.keyboard("{Control>}g{/Control}{Control>}a{/Control}")
    await waitFor(() => expect(status()).toContain(m.status_bar_selected({ count: 4 })))
    await user.keyboard("{Control>}g{/Control}{Escape}")
    await waitFor(() => expect(status()).not.toContain(m.status_bar_selected({ count: 4 })))
    await user.keyboard("{Control>}g{/Control}{Alt>}2{/Alt}")
    await waitFor(() => expect(rows()).toBe(2))
    expect(history.location.pathname).toBe("/review")
  })

  it("fires no single-key shortcut while the setting is off", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const rail = () => document.querySelector("aside")?.getAttribute("data-sidebar")
    setSingleKeyShortcuts(false)
    await user.click(screen.getByRole("button", { name: "Opener" }))
    await user.keyboard("?")
    await user.keyboard("[[")
    await user.keyboard("/")
    expect(history.location.pathname).toBe("/")
    expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull()
    expect(rail()).toBe("full")
    expect(screen.getByRole("textbox", { name: "Filter" })).not.toHaveFocus()
    // ⌘K / Ctrl+K stays on.
    expect(await openPalette(user)).toBeInTheDocument()
  })

  it("keeps single-key shortcuts working with focus on an aria-disabled button such as Forward at the end of history", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    // A fresh push puts the window at the end of its history: Forward is disabled but stays focusable, and Base UI
    // calls preventDefault on every key it gets.
    act(() => history.push("/projects"))
    await screen.findByRole("heading", { level: 1, name: "page /projects" })
    const forward = screen.getByRole("button", { name: m.history_forward() })
    await waitFor(() => expect(forward).toHaveAttribute("aria-disabled", "true"))
    const rail = () => document.querySelector("aside")?.getAttribute("data-sidebar")
    act(() => forward.focus())
    // "[[" is how user-event types one "[".
    await user.keyboard("[[")
    expect(rail()).not.toBe("full")
    await user.keyboard("[[")
    expect(rail()).toBe("full")
    act(() => forward.focus())
    await user.keyboard("?")
    const help = await screen.findByRole("dialog", { name: m.shortcuts_title() })
    // The dialog's switch carries its visible label as its name (F-49).
    expect(within(help).getByRole("switch", { name: m.shortcuts_single_key() })).toBeInTheDocument()
  })

  it("fires no single-key shortcut while a dialog is open", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/projects"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const rail = () => document.querySelector("aside")?.getAttribute("data-sidebar")
    await user.click(screen.getByRole("button", { name: "Opener" }))
    await user.keyboard("?")
    const help = await screen.findByRole("dialog", { name: m.shortcuts_title() })
    // Focus is inside the dialog, on no text field.
    await waitFor(() => expect(help.contains(document.activeElement)).toBe(true))
    await user.keyboard("{Control>}g{/Control}p")
    await user.keyboard("[[")
    expect(history.location.pathname).toBe("/")
    expect(rail()).toBe("full")
  })

  it("opens the palette with Ctrl+K from a text field, and Escape gives focus back to the opener", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/sessions"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })

    const notes = screen.getByRole("textbox", { name: "Notes" })
    await user.click(notes)
    await openPalette(user)
    await closePalette(user)
    await waitFor(() => expect(notes).toHaveFocus())

    const opener = screen.getByRole("button", { name: "Opener" })
    await user.click(opener)
    await openPalette(user)
    await closePalette(user)
    await waitFor(() => expect(opener).toHaveFocus())
    expect(history.location.pathname).toBe("/")
  })

  it("runs the highlighted palette result on Enter and toggles the sidebar with [", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/sessions"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const rail = () => document.querySelector("aside")?.getAttribute("data-sidebar")
    await user.click(screen.getByRole("button", { name: "Opener" }))
    expect(rail()).toBe("full")
    await user.keyboard("[[")
    expect(rail()).toBe("rail")
    await user.keyboard("[[")
    expect(rail()).toBe("full")

    await openPalette(user)
    await user.keyboard(m.nav_sessions())
    await user.keyboard("{Enter}")
    await waitFor(() => expect(history.location.pathname).toBe("/sessions"))
  })
})

describe("app Actions", () => {
  it("are one descriptor in the More menu and the palette", async () => {
    const user = userEvent.setup()
    libraryHost()
    renderShell(["/"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })

    await user.click(screen.getByRole("button", { name: m.common_more() }))
    await user.click(await screen.findByRole("menuitem", { name: new RegExp(m.shortcuts_show()) }))
    expect(await screen.findByRole("dialog", { name: m.shortcuts_title() })).toBeInTheDocument()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.shortcuts_title() })).toBeNull())

    const palette = await openPalette(user)
    await user.click(within(palette).getByRole("option", { name: m.shortcuts_show() }))
    expect(await screen.findByRole("dialog", { name: m.shortcuts_title() })).toBeInTheDocument()
  })
})

describe("issue counters", () => {
  it("open each registered owning page, filtered to the affected rows", async () => {
    const user = userEvent.setup()
    libraryHost()
    const { history } = renderShell(["/", "/sessions", "/projects/$projectId"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })

    await user.click(await screen.findByRole("button", { name: m.status_bar_warnings({ count: 2 }) }))
    const menu = await screen.findByRole("menu")
    const sessions = m.status_bar_issue_page({ page: m.nav_sessions(), count: "3" })
    const project = m.status_bar_issue_page({ page: "Cygnus HOO", count: "2" })
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([sessions, project])
    await user.click(within(menu).getByRole("menuitem", { name: project }))
    await waitFor(() => expect(history.location.pathname).toBe(`/projects/${PROJECT}`))
    expect(history.location.search).toBe("?issues=with-issues")

    await user.click(screen.getByRole("button", { name: m.status_bar_warnings({ count: 2 }) }))
    await user.click(await screen.findByRole("menuitem", { name: sessions }))
    await waitFor(() => expect(history.location.pathname).toBe("/sessions"))
  })

  it("show a count with no menu while none of its owning pages is registered", async () => {
    libraryHost()
    renderShell(["/"], "/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const status = windowStatusBar()
    expect(await within(status).findByRole("img", { name: m.status_bar_errors({ count: 1 }) })).toBeInTheDocument()
    expect(within(status).queryByRole("button", { name: m.status_bar_errors({ count: 1 }) })).toBeNull()
  })

  it("badge the source list's Sessions and Projects rows", async () => {
    libraryHost()
    renderShell(["/", "/sessions", "/projects"], "/")
    const nav = await screen.findByRole("navigation", { name: m.shell_nav_main() })
    await waitFor(() => expect(within(nav).getByText(m.shell_nav_sessions_badge({ count: 3 }))).toBeInTheDocument())
    expect(within(nav).getByText(m.shell_nav_projects_badge({ count: 2 }))).toBeInTheDocument()
  })

  it("badge the rows the counters count, not the issues on them (F-35)", async () => {
    // One session holds a danger and a warning issue, a second only a warning: 2 rows on Sessions, 3 issues.
    const two: IssueView = {
      issues: [
        issue({ id: "pin", kind: "pin-drift", severity: "danger", page: { kind: "sessions" }, owner: { kind: "session", id: "s1" } }),
        issue({ id: "drift", kind: "drift", severity: "warning", page: { kind: "sessions" }, owner: { kind: "session", id: "s1" } }),
        issue({ id: "drift2", kind: "drift", severity: "warning", page: { kind: "sessions" }, owner: { kind: "session", id: "s2" } }),
      ],
      dismissed: [],
      counts: { danger: 1, warning: 2, info: 0 },
      pages: [
        { severity: "danger", page: { kind: "sessions" }, count: 1, rows: 1 },
        { severity: "warning", page: { kind: "sessions" }, count: 2, rows: 2 },
      ],
      pageRows: [{ page: { kind: "sessions" }, rows: 2 }],
    }
    libraryHost({ library_issues: () => two })
    renderShell(["/", "/sessions"], "/")
    const nav = await screen.findByRole("navigation", { name: m.shell_nav_main() })
    await waitFor(() => expect(within(nav).getByText(m.shell_nav_sessions_badge({ count: 2 }))).toBeInTheDocument())
    expect(within(nav).queryByText(m.shell_nav_sessions_badge({ count: 3 }))).toBeNull()
    expect(within(windowStatusBar()).getByRole("button", { name: m.status_bar_warnings({ count: 2 }) })).toBeInTheDocument()
  })
})
