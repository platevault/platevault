/**
 * Calibration › Raw sets as Process rows (J36 S1-S7, J19 S7a; CAL-FR-26;
 * astro_plan-jjgp9): the row reads its state from the steps the library
 * holds, offers Stack with a Tool picker, Detect now, Cancel, Retry and Stack
 * again against the real commands, and refuses a tool that is not set up
 * before any write.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import { createQueryClient } from "@/api/query"
import { type AddPrerequisiteControls, AddPrerequisiteProvider } from "@/app/add-prerequisite"
import { m } from "@/lib/i18n"
import { routeSearch } from "@/lib/route-contract"
import { CalibrationPage } from "./calibration-page"

const ID = "22222222-2222-2222-2222-222222222222"
const PIX = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
const SIRIL = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
const FOLDER = { encoding: "unix-bytes", payload: [47, 111, 117, 116], display: "/out" }

type Step = { state: string; at: string | null; reason: string | null }
const todo: Step = { state: "todo", at: null, reason: null }
const done: Step = { state: "done", at: "2026-12-21T10:00:00Z", reason: null }
const steps = (over: Record<string, Partial<Step>>) => Object.fromEntries(["stack", "detect", "import", "register", "raws"].map((s) => [s, { ...todo, ...over[s] }]))
const process = (over: Record<string, Partial<Step>>) => ({ id: ID, revision: 4, sessionId: "s", kind: "dark", profileId: null, outputFolder: null, detected: null, stored: null, masterId: null, raws: null, steps: steps(over), createdAt: "", updatedAt: "" })
const profile = (id: string, name: string, kind: string) => ({ id, name, kind, executable: "/usr/bin/x", args: [], correctionRoute: "none", capabilityEvidence: {}, revision: 1, createdAt: "", updatedAt: "" })

const toStack = process({})
const stacking = process({ stack: done, detect: { state: "running" } })
const nameTaken = process({ stack: done, detect: done, import: { state: "failed", reason: "name_taken" } })
const detectFailed = process({ stack: done, detect: { state: "failed", reason: "tool_output_not_found" } })

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
})

interface Call {
  command: string
  args: Record<string, unknown>
}

function open(row: unknown, calls: Call[], readyTools: string[] = [PIX], entry = "/calibration", rows: unknown[] = [row], controls: AddPrerequisiteControls | null = null) {
  mockIPC((command, args) => {
    const fields = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return fields.handler
    if (command === "calibration_list_inputs") return []
    if (command === "calibration_processes") return rows
    if (command === "calibration_raws_retirement") return { processId: ID, revision: 4, handed: 20, stackCount: 20, blockers: [] }
    if (command === "prepare_profiles") return [profile(PIX, "PixInsight", "wbpp"), profile(SIRIL, "Siril", "siril")]
    if (command === "prepare_profile_check") return { profileId: fields.profileId, executable: readyTools.includes(fields.profileId as string) ? "ready" : "not_configured" }
    if (command === "library_pick_folder") return FOLDER
    if (command.startsWith("calibration_") && ["calibration_stack", "calibration_detect_now", "calibration_cancel_stack", "calibration_retry"].includes(command)) {
      calls.push({ command, args: fields })
      return row
    }
    return null
  })
  const root = createRootRoute()
  const route = createRoute({ getParentRoute: () => root, path: "/calibration", component: CalibrationPage, validateSearch: routeSearch("/calibration") })
  const router = createRouter({ routeTree: root.addChildren([route]), history: createMemoryHistory({ initialEntries: [entry] }) })
  const app = <RouterProvider router={router} />
  render(<QueryClientProvider client={createQueryClient()}>{controls ? <AddPrerequisiteProvider controls={controls}>{app}</AddPrerequisiteProvider> : app}</QueryClientProvider>)
  return router
}

const blocked = (button: HTMLElement) => button.getAttribute("aria-disabled") === "true" || button.hasAttribute("disabled")

async function rawSets() {
  await userEvent.click(await screen.findByRole("tab", { name: m.calibration_raw_sets() }))
}

async function stackDialog(tool: string) {
  await userEvent.click(await screen.findByRole("button", { name: `${m.verb_stack()}…` }))
  const dialog = await screen.findByRole("dialog")
  await userEvent.click(within(dialog).getByRole("combobox", { name: m.calibration_tool() }))
  await userEvent.click(await screen.findByRole("option", { name: tool }))
  return dialog
}

describe("Process rows", () => {
  it("reads To stack with the step strip, and Stack does nothing until a tool and folder are chosen", async () => {
    const calls: Call[] = []
    open(toStack, calls)
    await rawSets()
    expect(await screen.findByText(m.status_to_stack())).toBeTruthy()
    expect(screen.getByText(new RegExp(`${m.calibration_step_stack()} ${m.calibration_step_todo()}`))).toBeTruthy()
    await userEvent.click(await screen.findByRole("button", { name: `${m.verb_stack()}…` }))
    const dialog = await screen.findByRole("dialog")
    // FR-046: Stack stays available; with no tool chosen it focuses the Tool field, says why and writes nothing.
    const stack = within(dialog).getByRole("button", { name: m.verb_stack() })
    expect(blocked(stack)).toBe(false)
    await userEvent.click(stack)
    const tool = within(dialog).getByRole("combobox", { name: m.calibration_tool() })
    expect(tool).toHaveFocus()
    expect(tool).toBeInvalid()
    expect(tool).toHaveAccessibleDescription(m.calibration_stack_no_tool())
    expect(calls).toEqual([])
  })

  it("refuses a tool that is not set up, names Settings › Applications and writes nothing", async () => {
    const calls: Call[] = []
    open(toStack, calls, [PIX])
    await rawSets()
    const dialog = await stackDialog("Siril")
    await userEvent.click(within(dialog).getByRole("button", { name: `${m.import_choose_folder_title()}…` }))
    const stack = within(dialog).getByRole("button", { name: m.verb_stack() })
    await waitFor(() => expect(blocked(stack)).toBe(true))
    await userEvent.hover(stack)
    const link = await screen.findByRole("link", { name: m.domain_stack_not_set_up({ name: "Siril" }) })
    expect(link.getAttribute("href")).toContain("/settings/applications")
    await userEvent.click(stack)
    expect(calls).toEqual([])
  })

  it("with the shell's Locate overlay, names no Settings link that would close the Stack dialog (F-19)", async () => {
    const calls: Call[] = []
    // Stand-ins for the shell's overlays (the Settings forms are another area): only the Locate one is reached here.
    const none = () => null
    const controls: AddPrerequisiteControls = { camera: none, location: none, site: none, filter: none, reconnect: none, application: ({ name }) => <button type="button">{m.settings_locate_named({ name })}</button> }
    const router = open(toStack, calls, [PIX], "/calibration", [toStack], controls)
    await rawSets()
    const dialog = await stackDialog("Siril")
    await userEvent.click(within(dialog).getByRole("button", { name: `${m.import_choose_folder_title()}…` }))
    const stack = within(dialog).getByRole("button", { name: m.verb_stack() })
    await waitFor(() => expect(blocked(stack)).toBe(true))
    expect(await within(dialog).findByRole("button", { name: new RegExp(`^${m.settings_locate_named({ name: "Siril" })}`) })).toBeInTheDocument()
    await userEvent.hover(stack)
    expect(await screen.findByText(m.domain_stack_not_set_up({ name: "Siril" }))).toBeInTheDocument()
    expect(screen.queryByRole("link", { name: m.domain_stack_not_set_up({ name: "Siril" }) })).not.toBeInTheDocument()
    expect(router.state.location.pathname).toBe("/calibration")
    expect(calls).toEqual([])
  })

  it("stacks with the chosen tool and output folder", async () => {
    const calls: Call[] = []
    open(toStack, calls)
    await rawSets()
    const dialog = await stackDialog("PixInsight")
    await userEvent.click(within(dialog).getByRole("button", { name: `${m.import_choose_folder_title()}…` }))
    await userEvent.click(await within(dialog).findByRole("button", { name: m.verb_stack() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_stack", args: { processId: ID, profileId: PIX, outputFolder: FOLDER } }]))
  })

  it("shows a stacking row after a relaunch and offers Detect now and Cancel", async () => {
    const calls: Call[] = []
    open(stacking, calls)
    await rawSets()
    expect(await screen.findByText(m.calibration_status_stacking())).toBeTruthy()
    await userEvent.click(await screen.findByRole("button", { name: m.calibration_detect_now() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_detect_now", args: { processId: ID } }]))
    await userEvent.click(await screen.findByRole("button", { name: m.actions_for({ name: m.calibration_kind_dark() }) }))
    await userEvent.click(await screen.findByRole("menuitem", { name: m.verb_cancel() }))
    await waitFor(() => expect(calls.at(-1)).toEqual({ command: "calibration_cancel_stack", args: { processId: ID } }))
  })

  it("names Name taken at Import and retries the failed step only", async () => {
    const calls: Call[] = []
    open(nameTaken, calls)
    await rawSets()
    expect(await screen.findByText(`${m.session_step_failed({ step: m.calibration_step_import() })} · ${m.import_name_taken()}`)).toBeTruthy()
    await userEvent.click(await screen.findByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(calls).toEqual([{ command: "calibration_retry", args: { processId: ID } }]))
  })

  it("offers Stack again beside Retry after Detect failed", async () => {
    const calls: Call[] = []
    open(detectFailed, calls)
    await rawSets()
    expect(await screen.findByText(`${m.session_step_failed({ step: m.calibration_step_detect() })} · ${m.store_cal_tool_output_not_found()}`)).toBeTruthy()
    expect(await screen.findByRole("button", { name: m.verb_retry() })).toBeTruthy()
    await userEvent.click(await screen.findByRole("button", { name: m.actions_for({ name: m.calibration_kind_dark() }) }))
    await userEvent.click(await screen.findByRole("menuitem", { name: `${m.calibration_stack_again()}…` }))
    expect(await screen.findByRole("dialog")).toBeTruthy()
  })
  it("opens on the raw sets that wait to stack from the status bar's Calibration entry (J19 S7a)", async () => {
    const finished = { ...process({ stack: done, detect: done, import: done, register: done, raws: done }), id: "33333333-3333-3333-3333-333333333333", kind: "flat" }
    open(toStack, [], [PIX], "/calibration?view=raws&filter=to-stack", [toStack, finished])
    expect(await screen.findByText(m.status_to_stack())).toBeTruthy()
    expect(screen.queryByText(m.status_done())).toBeNull()
    expect(screen.queryByText(m.calibration_kind_flat())).toBeNull()
  })
})
