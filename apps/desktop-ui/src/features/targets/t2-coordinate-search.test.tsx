/**
 * Search the library by sky coordinates (LIB-FR-13, T2-U6): the page sends
 * the cone to the local library read, never the online lookup, lists the hits
 * nearest first with their separation, and says so when none lie in range.
 */
import { type AnyRoute, createMemoryHistory, createRoute } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createShellRouter } from "@/routes"
import { candidate, host as answers } from "./__fixtures__/targets-host"
import { TargetPage } from "./target"
import { TargetsPage } from "./targets"

const TEST_MS = 30_000
const M31 = candidate("t-m31", "M 31", { commonName: "Andromeda Galaxy" })
const M32 = candidate("t-m32", "M 32")

function host(...args: Parameters<typeof answers>) {
  const lib = answers(...args)
  mockIPC(lib.handler)
  return lib
}

function renderAt(url: string) {
  const history = createMemoryHistory({ initialEntries: [url] })
  const pages = (appWindow: AnyRoute): AnyRoute[] => [
    createRoute({ getParentRoute: () => appWindow, path: "/targets", component: TargetsPage }),
    createRoute({ getParentRoute: () => appWindow, path: "/targets/$targetId", component: TargetPage }),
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
  setLocale(DEFAULT_LOCALE)
})

async function openCoordinates(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: new RegExp(m.targets_coordinates_search_by()) }))
}

describe("Targets coordinate search", () => {
  it(
    "sends the typed cone to the local read and lists the hits with their separation",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        library_search_targets: () => [
          { candidate: M31, matchedAlias: null, rank: null, separationDeg: 0.25 },
          { candidate: M32, matchedAlias: null, rank: null, separationDeg: 0.5 },
        ],
      })
      renderAt("/targets")
      await openCoordinates(user)
      await user.type(await screen.findByRole("textbox", { name: m.targets_coordinates_ra() }), "10.68")
      await user.type(screen.getByRole("textbox", { name: m.targets_coordinates_dec() }), "41.27")
      await user.click(screen.getByRole("button", { name: m.targets_coordinates_search() }))
      const table = await screen.findByRole("table", { name: m.targets_coordinates() })
      expect(within(table).getByText("M 31")).toBeInTheDocument()
      expect(within(table).getByText("0.25°")).toBeInTheDocument()
      expect(lib.sent("library_search_targets")[0]?.args).toMatchObject({ query: null, cone: { raDeg: 10.68, decDeg: 41.27, radiusDeg: 1 }, limit: 20 })
      // No online lookup runs for a coordinate search.
      expect(lib.sent("targets_search")).toHaveLength(0)
    },
    TEST_MS,
  )

  it(
    "reads sexagesimal RA and Dec and sends one cone near the decimal point",
    async () => {
      const user = userEvent.setup()
      const lib = host({ library_search_targets: () => [] })
      renderAt("/targets")
      await openCoordinates(user)
      await user.type(await screen.findByRole("textbox", { name: m.targets_coordinates_ra() }), "00:42:44")
      await user.type(screen.getByRole("textbox", { name: m.targets_coordinates_dec() }), "+41:16:09")
      await user.click(screen.getByRole("button", { name: m.targets_coordinates_search() }))
      await waitFor(() => expect(lib.sent("library_search_targets")).toHaveLength(1))
      const cone = (lib.sent("library_search_targets")[0]?.args as { cone: { raDeg: number; decDeg: number } }).cone
      expect(cone.raDeg).toBeCloseTo(10.683333, 4)
      expect(cone.decDeg).toBeCloseTo(41.269167, 4)
      expect(screen.queryByText(m.targets_coordinates_ra_range())).toBeNull()
      expect(screen.queryByText(m.targets_coordinates_dec_range())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "refuses a cone out of range without reading, and says when no Target lies within the radius",
    async () => {
      const user = userEvent.setup()
      const lib = host({ library_search_targets: () => [] })
      renderAt("/targets")
      await openCoordinates(user)
      await user.type(await screen.findByRole("textbox", { name: m.targets_coordinates_ra() }), "400")
      await user.type(screen.getByRole("textbox", { name: m.targets_coordinates_dec() }), "41")
      await user.click(screen.getByRole("button", { name: m.targets_coordinates_search() }))
      expect(await screen.findByText(m.targets_coordinates_ra_range())).toBeInTheDocument()
      expect(lib.sent("library_search_targets")).toHaveLength(0)
      await user.clear(screen.getByRole("textbox", { name: m.targets_coordinates_ra() }))
      await user.type(screen.getByRole("textbox", { name: m.targets_coordinates_ra() }), "10")
      await user.click(screen.getByRole("button", { name: m.targets_coordinates_search() }))
      expect(await screen.findByText(m.targets_coordinates_none({ radius: "1.00°" }))).toBeInTheDocument()
      await waitFor(() => expect(lib.sent("library_search_targets")).toHaveLength(1))
    },
    TEST_MS,
  )
})
