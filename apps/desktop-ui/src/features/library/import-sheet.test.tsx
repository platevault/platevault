/**
 * Import opens as a sheet over the page the user was on (J42 S6): every
 * way to `/import` (a link, a history push such as the toolbar's and the
 * palette's, a deep link) opens it there, Esc closes it, focus goes back to
 * the opener and the page behind keeps its state.
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { type AnyRouter, createMemoryHistory, createRootRoute, createRoute, createRouter, Link, Outlet, RouterProvider, useRouter } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useEffect, useState } from "react"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest"
import type { NativePathWire, RemovableDevice } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { d } from "@/app/catalogue/dev-copy"
import { setLocale } from "@/app/preferences"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { AppRoot } from "@/app/root"
import { closePanel } from "@/app/ui-state"
import { createAppRouter, importRoute } from "@/routes"
import { ImportSheet } from "./import-sheet"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const CARD: RemovableDevice = { root: encode("/Volumes/Card-1"), name: "Card-1", layout: null }

let mounts = 0

/** A page with state of its own: a counter, a typed filter and a scrolled list. */
function BehindPage({ name }: { name: string }) {
  const router = useRouter()
  const [count, setCount] = useState(0)
  const [filter, setFilter] = useState("")
  useEffect(() => {
    mounts += 1
  }, [])
  return (
    <div>
      <h1>page {name}</h1>
      <button type="button" onClick={() => setCount((n) => n + 1)}>
        count {count}
      </button>
      <input aria-label="filter" value={filter} onChange={(event) => setFilter(event.target.value)} />
      <div data-testid="list" style={{ height: 50, overflow: "auto" }} />
      <Link to="/import">open import</Link>
      <button type="button" onClick={() => router.history.push("/import?location=loc-1")}>
        push import
      </button>
    </div>
  )
}

function renderAt(path: string) {
  // The app window's part that matters here: the page outlet and the sheet over it (routes.tsx draws AppShell).
  const root = createRootRoute({
    component: () => (
      <>
        <Outlet />
        <ImportSheet />
      </>
    ),
  })
  const tree = root.addChildren([
    createRoute({ getParentRoute: () => root, path: "/", component: () => <BehindPage name="/" /> }),
    createRoute({ getParentRoute: () => root, path: "/sessions", component: () => <BehindPage name="/sessions" /> }),
    importRoute(root, () => behind()),
  ])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: [path] }) })
  function behind(): AnyRouter["state"]["resolvedLocation"] {
    return router.state.resolvedLocation
  }
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { router, user: userEvent.setup() }
}

const sheet = () => screen.findByRole("dialog", { name: m.import_flow_title() })

beforeAll(() => setLocale(DEFAULT_LOCALE))
afterAll(() => setLocale(DEFAULT_LOCALE))
beforeEach(() => {
  mounts = 0
  mockIPC((command) => {
    if (command === "import_devices_list") return [CARD]
    if (command === "import_sources_list") return []
    if (command === "plugin:event|listen") return 1
    if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
    if (command === "library_list_locations" || command === "library_list_operations") return []
    return null
  })
})
afterEach(() => {
  cleanup()
  clearMocks()
  closePanel()
})

describe("Import sheet", () => {
  it("opens over the page from a link, closes on Esc, returns focus to the link and keeps the page's state", async () => {
    const { router, user } = renderAt("/sessions")
    await screen.findByRole("heading", { level: 1, name: "page /sessions" })
    await user.click(screen.getByRole("button", { name: "count 0" }))
    await user.type(screen.getByRole("textbox", { name: "filter" }), "Ha")
    const list = screen.getByTestId("list")
    list.scrollTop = 120

    const opener = screen.getByRole("link", { name: "open import" })
    await user.click(opener)
    const dialog = await sheet()
    expect(await screen.findByText("Card-1")).toBeInTheDocument()
    // The sheet sits over the page the user was on, which stays mounted.
    expect(router.state.location.pathname).toBe("/sessions")
    expect(router.state.location.search).toMatchObject({ sheet: "import" })
    expect(screen.getByRole("heading", { level: 1, name: "page /sessions", hidden: true })).toBeInTheDocument()
    expect(dialog).toHaveAttribute("aria-modal", "true")

    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    expect(router.state.location.pathname).toBe("/sessions")
    expect(router.state.location.search).not.toHaveProperty("sheet")
    await waitFor(() => expect(opener).toHaveFocus())
    expect(screen.getByRole("button", { name: "count 1" })).toBeInTheDocument()
    expect(screen.getByRole("textbox", { name: "filter" })).toHaveValue("Ha")
    expect(list.scrollTop).toBe(120)
    expect(mounts).toBe(1)
  })

  it("opens from a history push (the toolbar's and the palette's way) with its search, and the close button returns focus", async () => {
    const { router, user } = renderAt("/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    const opener = screen.getByRole("button", { name: "push import" })
    await user.click(opener)
    await sheet()
    expect(router.state.location.pathname).toBe("/")
    expect(router.state.location.search).toMatchObject({ sheet: "import", importLocation: "loc-1" })
    await user.click(screen.getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await waitFor(() => expect(opener).toHaveFocus())
    expect(mounts).toBe(1)
  })

  it("opens a deep link to /import over Home, keeping its import", async () => {
    const { router } = renderAt("/import?step=review&import=imp-9")
    await sheet()
    expect(router.state.location.pathname).toBe("/")
    // The step the link asked for travels with it.
    expect(router.state.location.search).toMatchObject({ sheet: "import", importId: "imp-9", importStep: "review" })
    expect(screen.getByRole("heading", { level: 1, name: "page /", hidden: true })).toBeInTheDocument()
  })

  it("leaves no second entry for the page behind: Home → Sessions → Import → Esc → Back lands on Home", async () => {
    const { router, user } = renderAt("/")
    await screen.findByRole("heading", { level: 1, name: "page /" })
    await router.navigate({ to: "/sessions" })
    await screen.findByRole("heading", { level: 1, name: "page /sessions" })
    await user.click(screen.getByRole("link", { name: "open import" }))
    await sheet()
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    await waitFor(() => expect(router.state.location.pathname).toBe("/sessions"))
    expect(router.state.location.search).not.toHaveProperty("sheet")
    router.history.back()
    await screen.findByRole("heading", { level: 1, name: "page /" })
    expect(router.state.location.pathname).toBe("/")
  })

  describe("in the app window", () => {
    const boot = async () => {
      const router = createAppRouter(createMemoryHistory({ initialEntries: ["/design-system"] }))
      render(<AppRoot router={router} client={createQueryClient()} />)
      await screen.findByRole("heading", { level: 1, name: d.nav_design_system() })
      return { router, user: userEvent.setup() }
    }

    it("opens from the toolbar's Import over the page, and Esc returns focus to the toolbar button", async () => {
      const { router, user } = await boot()
      // The window's own toolbar, not a catalogue specimen's.
      await waitFor(() => expect(document.querySelector('header[data-chrome] [data-action="import"]')).not.toBeNull())
      const opener = document.querySelector<HTMLElement>('header[data-chrome] [data-action="import"]')!
      await user.click(opener)
      await sheet()
      expect(router.state.location.pathname).toBe("/design-system")
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      await waitFor(() => expect(opener).toHaveFocus())
      expect(screen.getByRole("heading", { level: 1, name: d.nav_design_system() })).toBeInTheDocument()
    })

    it("opens from the command palette's Import… over Setup", async () => {
      const router = createAppRouter(createMemoryHistory({ initialEntries: ["/setup"] }))
      render(<AppRoot router={router} client={createQueryClient()} />)
      const user = userEvent.setup()
      await waitFor(() => expect(router.state.location.pathname).toBe("/setup"))
      await user.keyboard("{Control>}k{/Control}")
      const palette = await screen.findByRole("dialog")
      await user.type(within(palette).getByRole("combobox"), m.home_import_ellipsis())
      await user.keyboard("{Enter}")
      await sheet()
      expect(router.state.location.pathname).toBe("/setup")
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
      expect(router.state.location.pathname).toBe("/setup")
    })

    it("opens from the command palette's Import… over the page", async () => {
      const { router, user } = await boot()
      await user.keyboard("{Control>}k{/Control}")
      const palette = await screen.findByRole("dialog")
      await user.type(within(palette).getByRole("combobox"), m.home_import_ellipsis())
      await user.keyboard("{Enter}")
      await sheet()
      expect(router.state.location.pathname).toBe("/design-system")
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull())
    })
  })
})
