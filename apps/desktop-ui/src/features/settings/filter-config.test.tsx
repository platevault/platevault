/**
 * Settings › Equipment, the configured filters (F-33, PLAN-EQ-FR-04a) over the
 * settings host: a user's alias on a built-in filter is added, edited and
 * removed while the seeded ones stay, and a FILTER value no filter claims is
 * listed as unmapped with Map to a filter and Create filter.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { catalog, settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000
/** A menu item named `label`, with the ellipsis a dialog or confirmation adds. */
const item = (label: string) => new RegExp(`^${label}…?$`)

function serve(unmapped: { value: string; sessionIds: string[] }[] = []) {
  const base = catalog()
  base.unmapped = unmapped
  const host = settingsHost(base)
  mockIPC(async (command, args) => host.handler(command, args))
  return host
}

function renderAt(url: string) {
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: [url] }))} client={createQueryClient()} />)
  return userEvent.setup()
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
  localStorage.clear()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

describe("Settings › Equipment configured filters", () => {
  it(
    "adds an alias to a built-in filter, keeps the seeded ones and removes it again",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "L" })).closest("tr") as HTMLElement
      expect(within(row).getByText(/luminance/)).toBeVisible()
      await user.click(within(row).getByRole("button"))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.filterconf_add_alias()}`) }))
      const field = await screen.findByRole("textbox", { name: m.filterconf_alias_field() })
      expect(field).toHaveAttribute("maxlength", "24")
      await user.type(field, "Lumi 2")
      await user.click(screen.getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.sent("library_add_built_in_alias")).toEqual([{ filter: "L", alias: "Lumi 2" }]))
      const after = (await screen.findByText("Lumi 2")).closest("tr") as HTMLElement
      expect(within(after).getByText(/luminance/)).toBeVisible()

      await user.click(within(after).getByRole("button"))
      await user.click(await screen.findByRole("menuitem", { name: item(m.filterconf_remove_alias({ alias: "Lumi 2" })) }))
      await user.click(await screen.findByRole("button", { name: m.filterconf_remove_alias({ alias: "Lumi 2" }) }))
      await waitFor(() => expect(host.sent("library_remove_built_in_alias")).toEqual([{ filter: "L", alias: "Lumi 2" }]))
    },
    TEST_MS,
  )

  it(
    "keeps Save available with the alias empty: it focuses the alias and saves nothing (FR-046)",
    async () => {
      const host = serve()
      const user = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "L" })).closest("tr") as HTMLElement
      await user.click(within(row).getByRole("button"))
      await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.filterconf_add_alias()}`) }))
      const field = await screen.findByRole("textbox", { name: m.filterconf_alias_field() })
      await user.click(screen.getByRole("button", { name: m.settings_save() }))
      expect(field).toHaveFocus()
      expect(field).toBeInvalid()
      expect(host.sent("library_add_built_in_alias")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "lists a FILTER value no filter claims as unmapped, with its actions",
    async () => {
      serve([{ value: "Dual XYZ", sessionIds: ["s1", "s2"] }])
      const user = renderAt("/settings/equipment")
      const row = (await screen.findByRole("rowheader", { name: "Dual XYZ" })).closest("tr") as HTMLElement
      expect(within(row).getByText(m.filterconf_unmapped_state(), { selector: "td *, td" })).toBeVisible()
      await user.click(within(row).getByRole("button"))
      expect(await screen.findByRole("menuitem", { name: item(m.filterconf_unmapped_map()) })).toBeVisible()
      expect(screen.getByRole("menuitem", { name: item(m.filterconf_unmapped_create()) })).toBeVisible()
    },
    TEST_MS,
  )
})
