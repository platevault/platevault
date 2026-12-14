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

const escapeRegExp = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")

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

const named = (text: string) => new RegExp(`^${escapeRegExp(text)}…?$`)

/** The row of the field named `name`: the nearest ancestor of its textbox that holds one Save button. */
async function rowOf(name: string) {
  const field = await screen.findByRole("textbox", { name })
  let row: HTMLElement | null = field.parentElement
  while (row && within(row).queryAllByRole("button", { name: m.settings_save() }).length !== 1) row = row.parentElement
  if (!row) throw new Error(`no row holds ${name} and one Save button`)
  return { field, row, save: () => within(row).getByRole("button", { name: m.settings_save() }) }
}

describe("Settings › Naming", () => {
  it(
    "shows each frame type's own preview beside its field, with no dialog",
    async () => {
      renderNaming()
      const lights = await rowOf(m.naming_type_lights())
      const flats = await rowOf(m.naming_type_flats())
      // The paths come from the engine's sample for each type: the light sample has a target and no filter, the flat the reverse.
      // Neither string is in the static token table, so a static preview cannot produce them.
      await waitFor(() => expect(lights.field).toHaveAccessibleDescription(new RegExp(`${escapeRegExp(m.fields_template_preview())}: M31`)))
      expect(lights.field).toHaveAccessibleDescription(new RegExp(`${escapeRegExp(m.import_phase_excluded())}: filter`))
      await waitFor(() => expect(flats.field).toHaveAccessibleDescription(new RegExp(`${escapeRegExp(m.fields_template_preview())}: flats/Ha/2026-04-13`)))
      expect(flats.field).not.toHaveAccessibleDescription(/M31/)
      expect(lights.field).not.toHaveAccessibleDescription(/flats/)
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "names the engine's reason for a template it refuses, and refuses to save it",
    async () => {
      const { user } = renderNaming()
      const { field, save } = await rowOf(m.naming_type_lights())
      await user.clear(field)
      await user.type(field, "{{nope}")
      await waitFor(() => expect(field).toHaveAccessibleDescription(new RegExp(escapeRegExp(m.naming_template_error_unknown_token()))))
      expect(field).not.toHaveAccessibleDescription(new RegExp(escapeRegExp(m.action_failure_invalid_input().replace(/[.!?]$/, ""))))
      await waitFor(() => expect(save()).toHaveAttribute("aria-disabled", "true"))

      await user.clear(field)
      await user.type(field, "../{{target}")
      await waitFor(() => expect(field).toHaveAccessibleDescription(new RegExp(escapeRegExp(m.naming_template_error_path_traversal()))))
      expect(field).not.toHaveAccessibleDescription(new RegExp(escapeRegExp(m.naming_template_error_unknown_token())))
    },
    TEST_MS,
  )

  it(
    "saves a template that names no folder for the sample, from its own row only (STO-IMP-FR-07)",
    async () => {
      const { host, user } = renderNaming()
      const { field, row, save } = await rowOf(m.naming_type_lights())
      await user.clear(field)
      await user.type(field, "{{filter}")
      await waitFor(() => expect(field).toHaveAccessibleDescription(new RegExp(escapeRegExp(m.naming_sample_no_folder()))))
      expect(field).toHaveAccessibleDescription(new RegExp(`${escapeRegExp(m.import_phase_excluded())}: filter`))
      await waitFor(() => expect(save()).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(save())
      await waitFor(() => expect(host.sent("naming_save").map((args) => [args.frameType, args.template])).toEqual([["light", "{filter}"]]))
      expect(within(row).getAllByRole("button", { name: m.settings_save() })).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "edits one keyword at a time and sends the other unchanged",
    async () => {
      const { host, user } = renderNaming()
      const table = await screen.findByRole("table", { name: m.settings_label_group_keywords() })
      const row = within(table).getByRole("row", { name: new RegExp(escapeRegExp(m.targets_panel())) })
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
      const row = within(table).getByRole("row", { name: new RegExp(escapeRegExp(m.naming_keyword_group())) })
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
      await user.click(within(dialog).getByRole("button", { name: new RegExp(`^(${escapeRegExp(m.settings_save())}|${escapeRegExp(m.verb_retry())})$`) }))
      await waitFor(() => expect(host.sent("workflow_settings_save").map((args) => args.expectedRevision)).toEqual([5, 9]))
      expect(host.state.workflow.settings.keywords.group).toBe("SET")
    },
    TEST_MS,
  )
})
