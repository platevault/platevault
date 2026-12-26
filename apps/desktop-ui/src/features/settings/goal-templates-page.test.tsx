/**
 * Settings › Goal templates: a template's deadline rule and panel band save
 * with it (PRJ-FR-23, PRJ-FR-24). Applying a template copies them into a
 * Project; the library, not this page, keeps a later edit from reaching one.
 */
import { createMemoryHistory } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { GoalTemplate } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { AppRoot } from "@/app/root"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { createAppRouter } from "@/routes"
import { settingsHost, catalog } from "./__fixtures__/settings-host"

const MINE: GoalTemplate = { id: "tpl-1", name: "My LRGB", builtin: false, revision: 2, goals: [{ kind: "frame_count", channel: "L", goalFrames: 120 }], deadline: { kind: "finish_by", night: "2026-11-30" }, balanceBandPercent: 15 }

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
  act(() => setLocale(DEFAULT_LOCALE))
})

async function openEditor(template: GoalTemplate) {
  const host = settingsHost(catalog({ templates: [template] }))
  mockIPC((command, args) => (command === "goal_template_save" ? (host.handler(command, args), { ...template, revision: template.revision + 1 }) : host.handler(command, args)))
  render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/settings/goal-templates"] }))} client={createQueryClient()} />)
  const user = userEvent.setup()
  const row = (await screen.findByRole("rowheader", { name: template.name })).closest("tr") as HTMLElement
  await user.click(within(row).getByRole("button", { name: new RegExp(template.name) }))
  await user.click(await screen.findByRole("menuitem", { name: new RegExp(`^${m.settings_edit()}`) }))
  return { host, user, dialog: await screen.findByRole("dialog") }
}

describe("Goal templates deadline and band", { timeout: 30_000 }, () => {
  it("lists each template's deadline and band", async () => {
    const host = settingsHost(catalog({ templates: [MINE] }))
    mockIPC(host.handler)
    render(<AppRoot router={createAppRouter(createMemoryHistory({ initialEntries: ["/settings/goal-templates"] }))} client={createQueryClient()} />)
    const row = (await screen.findByRole("rowheader", { name: MINE.name })).closest("tr") as HTMLElement
    expect(within(row).getByText(m.domain_window_finish_by({ night: "30 Nov 2026" }))).toBeInTheDocument()
    expect(within(row).getByText(m.domain_balance_setting({ pct: "15" }))).toBeInTheDocument()
  })

  it("keeps Save available with the name cleared: it focuses the Name field, shows why and saves nothing (FR-046)", async () => {
    const { host, user, dialog } = await openEditor(MINE)
    const name = within(dialog).getByRole("textbox", { name: m.site_name() })
    await user.clear(name)
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    expect(name).toHaveFocus()
    expect(name).toBeInvalid()
    expect(name).toHaveAccessibleDescription(m.settings_name_required())
    expect(host.sent("goal_template_save")).toEqual([])
  })

  it("saves a season rule and a new band with the template", async () => {
    const { host, user, dialog } = await openEditor(MINE)
    await user.click(within(dialog).getByRole("button", { name: m.domain_window_rule_season() }))
    const band = within(dialog).getByRole("spinbutton", { name: new RegExp(m.template_band_label().replace("±", "\\±")) })
    await user.clear(band)
    await user.type(band, "20")
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(host.sent("goal_template_save")).toHaveLength(1))
    expect(host.sent("goal_template_save")[0]!).toMatchObject({ id: "tpl-1", deadline: { kind: "season" }, balanceBandPercent: 20, expectedRevision: 2 })
  })

  it("saves a Finish-by night", async () => {
    const { host, user, dialog } = await openEditor(MINE)
    expect(within(dialog).getByLabelText(m.deadline_night())).toHaveValue("30/11/2026")
    fireEvent.change(within(dialog).getByLabelText(m.deadline_night()), { target: { value: "24/12/2026" } })
    await user.click(within(dialog).getByRole("button", { name: m.settings_save() }))
    await waitFor(() => expect(host.sent("goal_template_save")).toHaveLength(1))
    expect(host.sent("goal_template_save")[0]!).toMatchObject({ deadline: { kind: "finish_by", night: "2026-12-24" }, balanceBandPercent: 15 })
  })
})
