/**
 * Settings › Naming: each frame type's template field with its live preview
 * beside it, and one Edit… per keyword (STO-IMP-FR-07, STO-IMP-FR-09; J41).
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { settingsHost } from "./__fixtures__/settings-host"

const TEST_MS = 30_000

function renderNaming() {
  const host = settingsHost()
  mockIPC(host.handler)
  const history = createMemoryHistory({ initialEntries: ["/settings/naming"] })
  render(<AppRoot router={createAppRouter(history)} client={createQueryClient()} />)
  return { host, user: userEvent.setup() }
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
  vi.restoreAllMocks()
  cleanup()
  clearMocks()
  act(() => setLocale(DEFAULT_LOCALE))
})

const named = (text: string) => new RegExp(`^${text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}…?$`)

describe("Settings › Naming", () => {
  it(
    "shows a template field with its own preview beside its field, with no dialog",
    async () => {
      renderNaming()
      const lights = await screen.findByRole("main")
      expect(await within(lights).findByRole("textbox", { name: m.naming_type_lights() })).toBeInTheDocument()
      await waitFor(() => expect(lights).toHaveTextContent("M31"))
      // The preview names the token it left out beside the path.
      expect(lights).toHaveTextContent(`${m.import_phase_excluded()}: filter`)
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "saves a template that names no folder for the sample, but not one with an unknown token (STO-IMP-FR-07)",
    async () => {
      const { host, user } = renderNaming()
      const group = await screen.findByRole("main")
      const field = await within(group).findByRole("textbox", { name: m.naming_type_lights() })
      const save = () => within(group).getByRole("button", { name: m.settings_save() })

      await user.clear(field)
      await user.type(field, "{{nope}")
      await waitFor(() => expect(save()).toHaveAttribute("aria-disabled", "true"))

      await user.clear(field)
      await user.type(field, "{{filter}")
      await waitFor(() => expect(group).toHaveTextContent(m.naming_sample_no_folder()))
      expect(group).toHaveTextContent(`${m.import_phase_excluded()}: filter`)
      await waitFor(() => expect(save()).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(save())
      await waitFor(() => expect(host.sent("naming_save").map((args) => args.template)).toEqual(["{filter}"]))
    },
    TEST_MS,
  )

  it(
    "edits one keyword at a time and sends the other unchanged",
    async () => {
      const { host, user } = renderNaming()
      const table = await screen.findByRole("table", { name: m.settings_label_group_keywords() })
      const row = within(table).getByRole("row", { name: new RegExp(m.targets_panel()) })
      await user.click(within(row).getAllByRole("button").at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      expect(within(dialog).queryByRole("textbox", { name: m.naming_keyword_group() })).not.toBeInTheDocument()
      const field = within(dialog).getByRole("textbox", { name: m.targets_panel() })
      const before = host.state.workflow.settings.keywords.group
      await user.clear(field)
      await user.type(field, "TILE")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      await waitFor(() => expect(host.state.workflow.settings.keywords).toEqual({ group: before, panel: "TILE" }))
    },
    TEST_MS,
  )

  it(
    "reads a stale revision again after the library refuses it, and the next save names the current one",
    async () => {
      const { host, user } = renderNaming()
      const table = await screen.findByRole("table", { name: m.settings_label_group_keywords() })
      const row = within(table).getByRole("row", { name: new RegExp(m.naming_keyword_group()) })
      await user.click(within(row).getAllByRole("button").at(-1)!)
      await user.click(await screen.findByRole("menuitem", { name: named(m.settings_edit()) }))
      const dialog = await screen.findByRole("dialog")
      host.state.workflow = { ...host.state.workflow, revision: 9 }
      const group = within(dialog).getByRole("textbox", { name: m.naming_keyword_group() })
      await user.clear(group)
      await user.type(group, "SET")
      await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(host.sent("workflow_settings_save").map((args) => args.expectedRevision)).toEqual([5])
      await waitFor(() => expect(host.sent("workflow_settings_get").length).toBeGreaterThan(1))
      expect(within(dialog).getByRole("textbox", { name: m.naming_keyword_group() })).toHaveValue("SET")
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${m.settings_save()}|${m.verb_retry()})$`) }))
      await waitFor(() => expect(host.sent("workflow_settings_save").map((args) => args.expectedRevision)).toEqual([5, 9]))
      expect(host.state.workflow.settings.keywords.group).toBe("SET")
    },
    TEST_MS,
  )
})
